# Phase 61 context: several mounts, part 2

Decisions taken 2026-12-21. Research: 61-RESEARCH.md. Phase 60 decisions D1-D4 still hold.

## Owner decisions (one-way doors)

- **E1 GC cut.** The engine's normal GC round is the cut over all mounted roots. The Phase 60
  guard (no GC while more than one root is mounted) is removed. No root stops during GC.
  Proof: new tests (conformance model with the shared writer set and cross-root dedup, plus
  each-step runs) show that GC beside several live roots keeps all data.
- **E2 `root list`.** A new `MOUNT` column between `FLAGS` and `PROPS`, and a `mounts` list in
  each JSON row. JSON `schema` stays 2 (additive). `mounted` keeps its meaning (a writer holds
  the lease). The new column also shows tag, pin and `--read-only` mounts of this machine.
- **E3 unmount and signals.** `unmount <mp>` waits only for that one mount, also for the first
  mount point; the store process lives on while other mounts run. A signal to the store
  process unmounts all mounts, each with a final commit, and names each busy mount point.
  A second signal still exits at once with no final commit.
- **E4 #740.** When a mount starts on a branch that has no commit, it makes the first commit of
  the branch at once (same tree as its base). This fixes `root list` and `root commit` for
  such branches.

## Reversible decisions (orchestrator)

- **R1 mount-to-ref link.** A local file `ctl/mount-<id>.ref` (small JSON: ref and access).
  Nothing goes into the shared store; the mount record that `report` reads has no names.
- **R2 report.** No paths in `slicefs report` (RPT-02 wins over the "mount point" wording of
  MULTI-08). One entry per mount, with `mount.N.role` and the run facts of joined mounts.
- **R3 one collector per store process**, not one per writable root.
- **R4 renew from the branch open on**, so a long replay of a joined root cannot lose its lease.
- **R5 macOS FUSE-T server match** (review IN-01) is fixed so a space in a mount point cannot
  end the server of another root.
- **R6** Each risk of 61-RESEARCH.md "Key risks" gets a named test (GC between a crash and a
  remount; a signal after the first mount point ended; the FSKit multi-mount CI step).

## Constraints

Store format 11 frozen (any layout change needs a read path); ctl schema 1. Tests on virtual
time. Linux FUSE only via scripts/docker-linux-test/run.sh; the macOS FSKit check must PASS,
not SKIP. One PR for the phase into develop. Docs through af:plain and docs-check.
