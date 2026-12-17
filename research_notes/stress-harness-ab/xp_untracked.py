#!/usr/bin/env python3
"""Experiment X (never committed to the harness): the commit loop of a timed, non-crash run
(serialize_off_target) takes no track, so the clock does not wait for its passes and they
overlap the ops, as in the real-time baseline."""
from pathlib import Path
p = Path("crates/slicefs-cli/tests/stress_harness.rs")
s = p.read_text()
old = '            let _track = stop.track("stress commit loop");\n'
assert s.count(old) == 1
s = s.replace(old, '            let _track = (ctx.cfg.secs.is_none() || ctx.cfg.crash).then(|| stop.track("stress commit loop"));\n')
p.write_text(s)
print("patched X")
