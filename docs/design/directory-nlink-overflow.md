# Directory link counts when an exact count no longer fits

**Status:** proposed design; not current format-11 behavior. See #670 and
#677. This proposal is for directories only.

## Decision

Keep the current 32-bit `nlink` FUSE field. A normal, live directory reports
`2 + immediate_subdirectories` while that value can be provided exactly.
When the next child would overflow it, switch to a persistent,
directory-only **unknown** state. Report `st_nlink = 1` in that state, as
[ext4 with DIR_NLINK does](https://docs.kernel.org/5.18/filesystems/ext4/dynamic.html).
One is a marker, not a real link count. Do not increment/decrement the
marker, wrap it to zero, or claim an exact count after the next removal.
Restoring an exact count is optional and needs a trusted count, bounded work,
and a coherent view of mutations; never rescan a huge directory on every
getattr. Ordinary file hard-link semantics are unchanged by this proposal.

## Compatibility and mutations

- If the marker is stored in existing directory `nlinks`, **fence old
  writable implementations before the first such write**. An old writer
  would otherwise increment one to two or decrement it to zero. Confirm
  read-only compatibility and feature negotiation; if they cannot be
  guaranteed, use a versioned representation. Do not turn this on in
  existing stores silently. Document migration/rollback and verify the
  behavior on 64-bit Linux FUSE and separately on FUSE-T/FSKit.
- Directory contents, not reported links, decide emptiness and determine
  whether removing or replacing a directory is legal. Current `rmdir`
  already checks `dir_is_empty`; preserve that property.
- Apply the same directory-only update rule to mkdir, rmdir, cross-parent
  rename/overwrite, import, seed and journal replay. A rename or replacement
  with zero net new children must not cause a spurious transition. An
  unknown count must not affect regular-file hard links or orphan handling.
- Check real clients that use numeric `st_nlink`, including traversal,
  backup/export, Linux and macOS adapters. An unknown marker may require a
  fallback enumeration by the client.

## Bounded regression

The integration fixture
`crates/slicefs-cli/tests/wide_dir_nlink_contract.rs` uses a handful of
directory entries. It seeds a parent counter at `u32::MAX - 1` to exercise
the real boundary without allocating any large namespace, and calls the same
namespace handlers the filesystem uses. The overflow contract remains
ignored until the feature is implemented; the structural-emptiness control
runs normally. Unignore the contract with the feature, and extend it with
reopen/replay, import, old-writer fencing and real-mount smoke coverage.

```shell
cargo test -p slicefs-cli --test wide_dir_nlink_contract
# Run when implementing the feature; fails on the current unchecked increment:
cargo test -p slicefs-cli --test wide_dir_nlink_contract -- --ignored
```
