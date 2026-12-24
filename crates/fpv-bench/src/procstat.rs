//! CPU time and peak memory of a running process, read from Linux `/proc`.

/// Linux reports CPU time in "clock ticks". The kernel ABI fixes this at 100
/// per second for userspace on every architecture we care about.
pub const TICKS_PER_SEC: f64 = 100.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    /// User + kernel CPU time used by all threads so far, in ticks.
    pub cpu_ticks: u64,
    /// Highest resident memory seen so far, in kB.
    pub peak_rss_kb: u64,
}

/// Parse `/proc/<pid>/stat`. The process name (field 2) is in parentheses and
/// may itself contain spaces or `)`, so we only trust what follows the LAST `)`.
pub fn cpu_ticks(stat: &str) -> Option<u64> {
    let after = &stat[stat.rfind(')')? + 1..];
    let mut f = after.split_whitespace();
    // `after` starts at field 3 (state); utime is field 14, stime field 15.
    let utime: u64 = f.nth(11)?.parse().ok()?;
    let stime: u64 = f.next()?.parse().ok()?;
    Some(utime + stime)
}

/// Parse the `VmHWM` ("high water mark") line of `/proc/<pid>/status`.
pub fn peak_rss_kb(status: &str) -> Option<u64> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// First number of `/proc/loadavg`: how many tasks wanted a CPU, averaged
/// over the last minute. Near 0 = idle machine. Above ~1 on a small laptop
/// means something else is competing and timings cannot be trusted.
pub fn load_1m(loadavg: &str) -> Option<f64> {
    loadavg.split_whitespace().next()?.parse().ok()
}

pub fn system_load_1m() -> Option<f64> {
    load_1m(&std::fs::read_to_string("/proc/loadavg").ok()?)
}

/// Returns `None` once the process is gone.
pub fn sample(pid: u32) -> Option<Sample> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    Some(Sample {
        cpu_ticks: cpu_ticks(&stat)?,
        peak_rss_kb: peak_rss_kb(&status)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_ticks_survives_weird_process_names() {
        let stat = "42 (a b) c)) S 1 42 42 0 -1 4194304 100 0 0 0 250 50 0 0 20 0 9 0 1 2 3";
        assert_eq!(cpu_ticks(stat), Some(300));
    }

    #[test]
    fn peak_rss_reads_high_water_mark() {
        let status = "Name:\tmpv\nVmPeak:\t  999 kB\nVmHWM:\t  123456 kB\nVmRSS:\t 1 kB\n";
        assert_eq!(peak_rss_kb(status), Some(123456));
    }

    #[test]
    fn load_reads_one_minute_average() {
        assert_eq!(load_1m("0.42 1.10 2.00 3/900 12345\n"), Some(0.42));
        assert_eq!(load_1m(""), None);
    }

    #[test]
    fn garbage_gives_none() {
        assert_eq!(cpu_ticks("nope"), None);
        assert_eq!(peak_rss_kb("nope"), None);
    }

    #[test]
    fn can_sample_ourselves() {
        assert!(sample(std::process::id()).unwrap().peak_rss_kb > 0);
    }
}
