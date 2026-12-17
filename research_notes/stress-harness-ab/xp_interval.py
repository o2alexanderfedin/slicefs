#!/usr/bin/env python3
"""Experiment Y (never committed to the harness): the commit loop keeps its track, but a timed,
non-crash run (serialize_off_target) commits every secs x 600 ms of virtual time, so each mode
makes 2 passes (one in the run and the final one), as the real-time baseline did on this host."""
from pathlib import Path
p = Path("crates/slicefs-cli/tests/stress_harness.rs")
s = p.read_text()
old = "        self.commit_loop_every(stop, COMMIT_EVERY)\n"
assert s.count(old) == 1
s = s.replace(old, "        self.commit_loop_every(stop, match self.cfg.secs {\n"
              "            Some(secs) if !self.cfg.crash => Duration::from_millis(secs * 600),\n"
              "            _ => COMMIT_EVERY,\n        })\n")
p.write_text(s)
print("patched Y")
