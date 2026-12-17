# Stress harness A/B: before and after Phase 56

Question: is the default `stress_harness` test binary slower after Phase 56 put it on the manual clock? (The manual clock is a test clock that moves only when the test moves it.) Source: deferred item 2 of Phase 56, and item (d) of the v2.7 audit (PR #691).

An A/B comparison runs two or more binaries in turn on the same host. A block is one palindrome sequence of runs, for example A B B A.

Binaries (debug builds; `ab.py build` makes each one):
- A: `e8b89382`, the last commit before the manual clock (the 56-05 baseline).
- B: `b177d260`, develop before the fix.
- C: `444d68dd`, the end of the Phase 56 work on the harness.
- X, Y: B with `xp_untracked.py` or `xp_interval.py` (experiments; never merged).
- F: `f6603177`, the first fix.
- G: `431af6d3`, the fix after the owner decision (one-file mode of `serialize_off_target` keeps 250 ms).
- M: F with `xp_mutant.py` (the guard must fail).

Folders (each folder has `runs.tsv`, `tests.tsv`, `table.txt`, `progress.txt` and `log/`):
- `run1-abc`: A, B, C, 5 blocks.
- `run2-phases`: A and B with `phases_patch.py`, 3 blocks; `phases.txt`.
- `run3-xy`: A, B, X and Y with `phases_patch.py`, 3 blocks; `phases.txt`.
- `run4-abf`: A, B, F, 5 blocks (the result of the first fix).
- `run5-f-phases`: F with `phases_patch.py`, 4 runs; `phases.txt`.
- `mutant`: M, `serialize_off_target` only.
- `run6-ag`: A and G, 4 blocks (the result of the final fix): median pair ratio 0.976, G slower in 1 of 8 pairs.

To run it again:

    python3 ab.py build e8b89382 bin/A
    python3 ab.py build <commit> bin/F
    python3 ab.py run --bin A=bin/A --bin F=bin/F --blocks 5 --out out
    python3 ab.py report out/runs.tsv
    python3 ab.py build <commit> bin/Fp --patch phases_patch.py
    python3 phases.py <run folder of the patched binaries>
