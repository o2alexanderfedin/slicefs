#!/usr/bin/env python3
"""Add one `STRESSAB` line per stress `run()` to crates/slicefs-cli/tests/stress_harness.rs.

For `ab.py build --patch phases_patch.py`: run in the root of a scratch
worktree, never committed. It fits the file before (e8b89382) and after
(develop) the manual clock. The line has, in real time: the wall time of
setup, workers (with the commit thread) and verify; the start (Unix ms); the
ops; the commit passes of the harness (count, sum, max; `timed_commit` itself
times on the clock of the file system, which is virtual on a manual run),
split at the pause points of `commit_timer::commit` into the sync before the
gate, the gate wait and cut, and the part after the gate; the
sums over the workers of handler time and gate wait; and (manual clock only)
the sum of the time that the workers spend in `ManualClock::advance`.
"""
from pathlib import Path

p = Path("crates/slicefs-cli/tests/stress_harness.rs")
s = p.read_text()


def once(old, new, at=0):
    i = s.index(old, at)
    return s[:i] + new + s[i + len(old):]


FIELDS = ["ab_adv_ns", "ab_commit_ns", "ab_commit_max_ns", "ab_commits", "ab_pre_ns", "ab_cut_ns", "ab_post_ns"]
# The real time of each part of a commit pass, from the pause points of commit_timer::commit (on the commit thread).
s = once("\nfn run(cfg: Config) -> Outcome {\n",
         "\nthread_local! { static AB_PAUSE: std::cell::Cell<(Option<Instant>, Option<Instant>)> = const { std::cell::Cell::new((None, None)) }; }\n"
         "\nfn run(cfg: Config) -> Outcome {\n")
s = once("    ops_done: AtomicUsize,\n", "    ops_done: AtomicUsize,\n" + "".join(f"    {f}: AtomicU64,\n" for f in FIELDS))
assert s.count("ops_done: AtomicUsize::new(0),") >= 1
s = s.replace("ops_done: AtomicUsize::new(0),",
              "ops_done: AtomicUsize::new(0), " + " ".join(f"{f}: AtomicU64::new(0)," for f in FIELDS))
if "            manual.advance(OP_TIME);\n" in s:
    s = once("            manual.advance(OP_TIME);\n",
             "            let ab_a = Instant::now();\n            manual.advance(OP_TIME);\n"
             "            self.ab_adv_ns.fetch_add(ab_a.elapsed().as_nanos() as u64, Ordering::Relaxed);\n")
s = once("                match timed_commit(&self.fs, &self.gate) {\n",
         """                let ab_c = Instant::now();
                let ab_r = timed_commit(&self.fs, &self.gate);
                let ab_end = Instant::now();
                let ab_n = (ab_end - ab_c).as_nanos() as u64;
                if let (Some(w), Some(rel)) = AB_PAUSE.with(|c| c.replace((None, None))) {
                    self.ab_pre_ns.fetch_add((w - ab_c).as_nanos() as u64, Ordering::Relaxed);
                    self.ab_cut_ns.fetch_add((rel - w).as_nanos() as u64, Ordering::Relaxed);
                    self.ab_post_ns.fetch_add((ab_end - rel).as_nanos() as u64, Ordering::Relaxed);
                }
                self.ab_commit_ns.fetch_add(ab_n, Ordering::Relaxed);
                self.ab_commit_max_ns.fetch_max(ab_n, Ordering::Relaxed);
                self.ab_commits.fetch_add(1, Ordering::Relaxed);
                match ab_r {
""")
r = s.index("fn run(cfg: Config) -> Outcome {\n")
s = once("fn run(cfg: Config) -> Outcome {\n",
         "fn run(cfg: Config) -> Outcome {\n    let ab_t0 = Instant::now();\n"
         "    let ab_start = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();\n", r)
s = once("    let gate = fs.commit_gate();\n", """    fs.test_set_pause_hook(Some(Arc::new(|at| {
        AB_PAUSE.with(|c| {
            let (w, rel) = c.get();
            match at {
                slicefs_cli::filesystem::Pause::CommitGateWait => c.set((Some(Instant::now()), rel)),
                slicefs_cli::filesystem::Pause::CommitGateReleased => c.set((w, Some(Instant::now()))),
                _ => {}
            }
        })
    })));
    let gate = fs.commit_gate();
""", r)
s = once("    std::thread::scope(|s| {\n", "    let ab_setup = ab_t0.elapsed();\n    std::thread::scope(|s| {\n", r)
s = once("    match cfg.mode {\n        Mode::OneFile => mismatches.extend(verify_files(&ctx)),",
         "    let ab_work = ab_t0.elapsed();\n"
         "    match cfg.mode {\n        Mode::OneFile => mismatches.extend(verify_files(&ctx)),", r)
s = once("    let ops = ctx.ops_done.load(Ordering::SeqCst);\n",
         """    let ab_verify = ab_t0.elapsed();
    let ab_sum = |h: &Histogram<u64>| h.mean() * h.len() as f64 / 1e6;
    let ab_ms = |a: &AtomicU64| a.load(Ordering::Relaxed) as f64 / 1e6;
    println!(
        "STRESSAB mode={} start_ms={} setup_ms={} work_ms={} verify_ms={} ops={} commits={} commit_sum_ms={:.0} commit_max_ms={:.0} commit_pre_ms={:.0} commit_cut_ms={:.0} commit_post_ms={:.0} op_sum_ms={:.0} gate_wait_sum_ms={:.0} adv_sum_ms={:.0}",
        cfg.mode.name(),
        ab_start,
        ab_setup.as_millis(),
        (ab_work - ab_setup).as_millis(),
        (ab_verify - ab_work).as_millis(),
        ctx.ops_done.load(Ordering::SeqCst),
        ctx.ab_commits.load(Ordering::Relaxed),
        ab_ms(&ctx.ab_commit_ns),
        ab_ms(&ctx.ab_commit_max_ns),
        ab_ms(&ctx.ab_pre_ns),
        ab_ms(&ctx.ab_cut_ns),
        ab_ms(&ctx.ab_post_ns),
        total.ops.iter().map(ab_sum).sum::<f64>(),
        ab_sum(&total.gate_wait),
        ab_ms(&ctx.ab_adv_ns),
    );
    let ops = ctx.ops_done.load(Ordering::SeqCst);
""", r)
p.write_text(s)
print("patched", p)
