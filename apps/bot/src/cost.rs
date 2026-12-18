//! What the bot process costs its machine (the load test plans how many
//! riders each machine runs with it): resident memory and CPU time, from
//! the operating system (Linux, macOS, Windows), sampled in the loop.

use std::time::Instant;

use crate::report::ProcessCost;

/// Samples the own process's memory and CPU time.
pub struct CostMeter {
    sys: sysinfo::System,
    pid: Option<sysinfo::Pid>,
    started: Instant,
    cpu0_s: f64,
    peak_rss_mb: f64,
    last: Option<(f64, f64)>,
}

impl Default for CostMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl CostMeter {
    pub fn new() -> Self {
        let mut m = Self {
            sys: sysinfo::System::new(),
            pid: sysinfo::get_current_pid().ok(),
            started: Instant::now(),
            cpu0_s: 0.0,
            peak_rss_mb: 0.0,
            last: None,
        };
        if let Some((_, cpu)) = m.sample() {
            m.cpu0_s = cpu;
        }
        m
    }

    /// (RSS in MB, CPU seconds of the process so far).
    fn sample(&mut self) -> Option<(f64, f64)> {
        let pid = self.pid?;
        self.sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::Some(&[pid]),
            false,
            sysinfo::ProcessRefreshKind::nothing()
                .with_memory()
                .with_cpu(),
        );
        let p = self.sys.process(pid)?;
        let rss = p.memory() as f64 / (1024.0 * 1024.0);
        let cpu = p.accumulated_cpu_time() as f64 / 1000.0;
        self.peak_rss_mb = self.peak_rss_mb.max(rss);
        self.last = Some((rss, cpu));
        Some((rss, cpu))
    }

    /// The cost since the meter was made, for `riders` riders.
    pub fn cost(&mut self, riders: u32) -> Option<ProcessCost> {
        let (rss, cpu) = self.sample()?;
        let run_s = self.started.elapsed().as_secs_f64().max(1e-3);
        let cpu_s = (cpu - self.cpu0_s).max(0.0);
        let cores = cpu_s / run_s;
        let n = f64::from(riders.max(1));
        Some(ProcessCost {
            rss_mb: rss,
            peak_rss_mb: self.peak_rss_mb,
            cpu_s,
            cpu_cores: cores,
            riders,
            rss_mb_per_rider: rss / n,
            cpu_cores_per_rider: cores / n,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_own_process_is_measured() {
        let mut m = CostMeter::new();
        // Some work to see.
        let mut x = 0u64;
        for i in 0..5_000_000u64 {
            x = x.wrapping_mul(31).wrapping_add(i);
        }
        std::hint::black_box(x);
        let c = m.cost(4).expect("measurable here");
        assert!(c.rss_mb > 1.0 && c.peak_rss_mb >= c.rss_mb, "{c:?}");
        assert!(c.cpu_s >= 0.0 && c.cpu_cores >= 0.0, "{c:?}");
        assert!((c.rss_mb_per_rider * 4.0 - c.rss_mb).abs() < 1e-9);
        assert!(c.line().contains("per rider"));
    }
}
