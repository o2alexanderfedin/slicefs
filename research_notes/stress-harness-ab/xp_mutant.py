#!/usr/bin/env python3
"""Mutant of the fix f6603177 (never committed to the harness): serialize_off_target goes back to the
250 ms commit interval. Its check_timed must then fail (5 passes, want 2)."""
from pathlib import Path
p = Path("crates/slicefs-cli/tests/stress_harness.rs")
s = p.read_text()
old = "            commit_every: Duration::from_secs(1),\n"
assert s.count(old) == 1
s = s.replace(old, "            commit_every: COMMIT_EVERY,\n")
p.write_text(s)
print("patched mutant")
