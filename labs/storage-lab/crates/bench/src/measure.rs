//! What a part of a run costs: counters, CPU time, wall time, peak RAM.

use crate::report::Metric;
use lab_facade::{World, names};
use std::collections::BTreeMap;
use std::time::Instant;

/// A counter and its metric.
const COUNTERS: [(&str, &str); 12] = [
    (names::SYNCS, "syncs_count"),
    (names::REQ_PUT, "req_put_count"),
    (names::REQ_GET, "req_get_count"),
    (names::REQ_HEAD, "req_head_count"),
    (names::REQ_LIST, "req_list_count"),
    (names::REQ_CAS, "req_cas_count"),
    (names::REQ_DELETE, "req_delete_count"),
    (names::REQ_UPLOAD, "req_upload_count"),
    (names::WRITE_BYTES, "write_bytes"),
    (names::READ_BYTES, "read_bytes"),
    (names::GC_COPY_BYTES, "gc_copy_bytes"),
    (names::MAX_CALL_BYTES, "max_call_bytes"),
];

/// A counter that only a world on real storage has, and its metric. The
/// metric is of the group info: `tolerance.py` reports it and does not judge
/// it, so the verdict stays that of the metrics in PREREG.md. A world with no
/// such counter gives no metric.
const EXTRA: [(&str, &str); 1] = [("fs_syncs", "fs_syncs_info")];

/// The counters of requests start with this.
const REQ: &str = "req_";
/// The counters of contract calls start with this.
const CALL: &str = "call.";

type Counts = BTreeMap<&'static str, u64>;

/// The start of a measured part.
pub struct Mark {
    counts: Counts,
    cpu_s: f64,
    at: Instant,
}

/// The cost of a measured part.
#[derive(Clone, Debug, Default)]
pub struct Cost {
    counts: Counts,
    /// User and system time of the process.
    pub cpu_s: f64,
    /// Wall time.
    pub wall_s: f64,
}

impl Mark {
    /// Starts a part.
    pub fn new(world: &dyn World) -> Mark {
        Mark {
            counts: world.meter().snapshot(),
            cpu_s: usage().0,
            at: Instant::now(),
        }
    }

    /// Ends the part. The maximum of a call has no difference, so it is the
    /// value of the whole life of the world.
    pub fn cost(&self, world: &dyn World) -> Cost {
        let wall_s = self.at.elapsed().as_secs_f64();
        let cpu_s = usage().0 - self.cpu_s;
        let mut counts = world.meter().snapshot();
        for (name, n) in &mut counts {
            if *name != names::MAX_CALL_BYTES {
                *n -= self.counts.get(name).copied().unwrap_or(0);
            }
        }
        Cost {
            counts,
            cpu_s,
            wall_s,
        }
    }
}

impl Cost {
    /// Adds the cost of one more part.
    pub fn add(&mut self, other: &Cost) {
        for (name, n) in &other.counts {
            let sum = self.counts.entry(name).or_default();
            if *name == names::MAX_CALL_BYTES {
                *sum = (*sum).max(*n);
            } else {
                *sum += n;
            }
        }
        self.cpu_s += other.cpu_s;
        self.wall_s += other.wall_s;
    }

    /// One counter.
    pub fn count(&self, name: &str) -> u64 {
        self.counts.get(name).copied().unwrap_or(0)
    }

    /// The requests of all kinds.
    pub fn requests(&self) -> u64 {
        let req = self.counts.iter().filter(|(n, _)| n.starts_with(REQ));
        req.map(|(_, n)| n).sum()
    }

    /// The contract calls, by name.
    pub fn calls(&self) -> impl Iterator<Item = (&'static str, u64)> {
        self.counts
            .iter()
            .filter_map(|(name, n)| Some((name.strip_prefix(CALL)?, *n)))
    }

    /// The metrics that every workload has. A counter that no call changed
    /// is 0.
    pub fn metrics(&self) -> Vec<Metric> {
        let mut out = Vec::new();
        for (counter, metric) in COUNTERS {
            if counter == names::WRITE_BYTES {
                out.push(Metric::new("req_all_count", self.requests() as f64));
            }
            out.push(Metric::new(metric, self.count(counter) as f64));
        }
        for (counter, metric) in EXTRA {
            if self.counts.contains_key(counter) {
                out.push(Metric::new(metric, self.count(counter) as f64));
            }
        }
        // The peak of the whole process, the set-up too.
        out.push(Metric::new("maxrss_bytes", usage().1 as f64));
        out.push(Metric::new("cpu_s", self.cpu_s));
        out.push(Metric::new("wall_s", self.wall_s));
        out
    }
}

/// The median, or 0 of nothing.
pub fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    match v.len() {
        0 => 0.0,
        n => (v[(n - 1) / 2] + v[n / 2]) / 2.0,
    }
}

/// The CPU seconds and the peak RSS in bytes of this process.
fn usage() -> (f64, u64) {
    // SAFETY: rusage is plain data, so zero is a value of it.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: the pointer is to a live value of the right type.
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    assert_eq!(rc, 0, "getrusage of this process");
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    // macOS gives bytes, Linux gives KiB.
    let unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
    (
        seconds(u.ru_utime) + seconds(u.ru_stime),
        u.ru_maxrss as u64 * unit,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::valid_name;

    #[test]
    fn every_common_metric_name_is_valid() {
        for m in Cost::default().metrics() {
            assert!(valid_name(&m.name), "{}", m.name);
        }
    }

    #[test]
    fn a_counter_of_real_storage_is_a_metric_of_the_group_info() {
        let mut cost = Cost::default();
        let names = |c: &Cost| c.metrics().into_iter().map(|m| m.name).collect::<Vec<_>>();
        assert!(!names(&cost).contains(&"fs_syncs_info".to_string()));
        cost.counts.insert("fs_syncs", 7);
        let metrics = cost.metrics();
        let m = metrics.iter().find(|m| m.name == "fs_syncs_info").unwrap();
        assert_eq!(m.value, 7.0);
        assert!(valid_name(&m.name));
        // The group info is the last in the table.
        let table = crate::report::table(&metrics);
        let last: Vec<&str> = table.lines().last().unwrap().split_whitespace().collect();
        assert_eq!(last, ["fs_syncs_info", "7"]);
    }

    #[test]
    fn the_median_of_an_even_list_is_between_its_middle_values() {
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&mut [4.0, 1.0, 2.0, 3.0]), 2.5);
        assert_eq!(median(&mut []), 0.0);
    }

    #[test]
    fn the_peak_ram_is_in_bytes() {
        // No process with a Rust runtime fits in 256 KiB, and no test needs
        // 64 GiB.
        assert!((256 << 10..64 << 30).contains(&usage().1));
    }
}
