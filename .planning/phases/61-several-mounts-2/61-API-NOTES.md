Public API changes of Phase 61 for a program that embeds SliceFS (crate `slicefs`)

Changes that can stop a build:

1. `signals::install`: the stop function now returns `Vec<PathBuf>`, not `bool`. Return the mount points that did not unmount (busy). Return an empty list when all mount points unmounted. The old `true` is now an empty list. The process prints the new text of `signals::stop_text`.
2. `config::HostConfig` has a new public field, `run_dir: Option<PathBuf>`. Add this field to each struct literal of `HostConfig` (for example `run_dir: None`).
3. `gc::run_gc` and `gc::gc_report` now need `Sync` on the app. `App` is `Sync`. Thus a call with `App` builds as before.

New items:

4. `mount::start_with_lines`: the same as `mount::start`, but the mount writes its lines (for example the `Replayed` line) to a line sink (`lease::Sink`), not to stdout.
5. `signals::stop_text(sig, busy)`: the text that the process prints at the first signal.
6. `config::ConfigBuilder::run_dir`: sets the run folder.

Changed behavior:

7. `HostPlaces::ctl_dir` of a store at a URL (`s3://`): if the config has a run folder (`run_dir`), the `ctl/` folder is `<run_dir>/store-<digest>/ctl`. The digest covers the store location and the S3 endpoint. The folder is the same for each `--local-dir`. If the config has no run folder, `ctl/` stays in the journal folder in `--local-dir`, as in v2.7.0. A folder store keeps `<store>/ctl`.
8. A config that a program builds in code (`ConfigBuilder`) has no run folder. Only the command line gives a default (`SLICEFS_RUN_DIR`, else `$XDG_STATE_HOME/slicefs`, else `~/.local/state/slicefs`). Thus, to get one store process for each `s3://` store, the program must set `run_dir`. If the program does not set it, two mounts of one `s3://` store with two `--local-dir` values become two store processes, as in v2.7.0. The mount then prints a note.
9. If the config has a run folder, a mount of an `s3://` store does not start while a mount of an older release holds its lock in the old `ctl/` place in `--local-dir`.
10. `mount::start` of a branch with no commit now makes the first commit of the branch at once (the same tree as its base).
11. GC (`gc::run_gc`, `gc::gc_report` and the timer of `--gc-interval`) now runs while two or more roots of one store are mounted. One store process runs one collector thread for all its writable roots.

Output changes (added items only):

12. `slicefs root list` and `pin list` have a new `MOUNT` column. Each JSON row has a new key, `mounts`. The JSON `schema` stays 2.
13. `slicefs report` has a new key, `mount.N.role` (`first`, `joined`, `alone`). It also lists a `--read-only` mount alone.

The store format (11), the ctl schema (1) and the JSON schema (2) do not change.
