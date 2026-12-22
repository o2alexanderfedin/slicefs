This release reads and writes store format 11. This is the same format as `v2.6.0` and `v2.7.0`. This release reads the stores of these releases with no conversion. A store can now have two new folders: `sindex/` (the store index) and `badcopy/` (the records of bad copies). The binaries of `v2.6.0` and `v2.7.0` still work on a store that has these folders. A test did these steps with each of the two binaries: `root create`, `root clone`, a branch write, `scrub`, `gc` and `rehash --dry-run`. These older binaries do not read the two folders, and they do not change them.

### Several mounts of one store

- One store process now serves several mounts of one store (#92).
- The first `slicefs mount` of a store on a machine becomes the store process of the store. A later `slicefs mount` of the same store sends a request to the store process. Then the store process also serves the new mount.
- The later command stays in the foreground until its own mount ends. The store process ends after the last mount of the store ends. A store process serves a maximum of 64 mounts.
- Each mount has its own root (`--branch`, `--root`, `--commit` or `--temp`) and its own mount point. Each mount also has its own values of `--read-only`, `--follow-interval`, `--tar`, `--force-takeover`, `--hash` and `--chunk-profile`.
- The other options are options of the whole store. Examples: `--local-dir`, `--workers`, `--commit-interval`, `--gc-interval` and `mount.unmount_limit`. The first mount sets these options. When a later mount gives a different value, SliceFS refuses the mount. The message names the option and the two values.
- A commit of one root does not stop the writes to another root. When two roots write the same data, the store keeps the data one time.
- A branch has one writable mount. SliceFS refuses a second writable mount of the same branch, also with `--force-takeover`. The message names the mount point of the first mount. A tag, a pin or a `--read-only` mount can run next to the writable mounts.
- `slicefs gc` and the collector of `--gc-interval` run while several roots are mounted. One store process runs one collector thread for all its writable roots.
- After a crash of the store process, each root replays its own write log.
- `slicefs unmount <mountpoint>` waits only for the mount at that mount point. The other mounts of the store process continue.
- While two or more roots of the store are mounted, SliceFS refuses `slicefs root commit` with no ref. Give the ref.
- A mount of a branch with no commit now makes the first commit of the branch when the mount starts. Thus `root list` and `root commit` know the branch immediately.
- `slicefs root list` and `slicefs pin list` have a new column, `MOUNT`. It shows the mount points of each ref on this machine, or `-`. Each JSON row has the new key `mounts`. The JSON `schema` stays 2.
- A store at a URL (`s3://`): the new key `run_dir` (variable `SLICEFS_RUN_DIR`) sets the run folder. The default is `$XDG_STATE_HOME/slicefs`, then `$HOME/.local/state/slicefs`. The `ctl/` folder of the store goes into this run folder. Thus all mounts of one `s3://` store on one machine find one store process, also with different `--local-dir` values. With no run folder, `ctl/` stays in `--local-dir`, as in `v2.7.0`. Then the mount prints a note.
- After an update from `v2.7.0`, let the mounts of the older release end before you start a mount of the same store with this release. A store process of an older release cannot add a mount. Thus this release refuses the new mount, and the message tells you why.
- See `slicefs mount --help`, `docs/user/commands.md` and `docs/user/limits.md`.

### Stop at the first signal: `mount.unmount_limit`

- At the first SIGTERM, SIGINT or SIGHUP, the store process unmounts each mount. Each mount gets its final commit.
- Each mount has a time limit to unmount. The new key `mount.unmount_limit` (variable `SLICEFS_MOUNT_UNMOUNT_LIMIT`, no flag) sets this limit in whole seconds. The default is 5 s. The key is an option of the whole store.
- A mount can still be busy at the limit, for example when a program has a file open in it. Then SliceFS writes one line that names the mount point. SliceFS removes the mount point (Linux: a lazy unmount; macOS: a forced unmount) and stops the FUSE session of that mount. The mount still gets its final commit. The programs with open files in that mount get I/O errors.
- Before, a busy mount continued to run until a second signal. In Docker, a busy mount then got no final commit, because Docker stops a container 10 s after its stop signal (#608). The limit does not include the final commit. On a store in a folder, the final commit is normally fast, and the full stop now ends in these 10 s. On a store at a URL (`s3://`), the final commit uploads the last pack. This can take more time. Then give the container a longer stop timeout, for example `docker stop -t 60`.
- A second signal still stops the process immediately. The mounts that still run get no final commit.

### Faster branch open: the store index

- The collector now writes a store index in the folder `sindex/` (#709). The index is a list of each object and the pack that has the object. With the index, a branch open does not read the table of each pack.
- On an older store, the first `slicefs gc` of this release builds the index. A mount with `--gc-interval` also builds it. After that, a writer writes a small delta at each commit. A later collector round merges the deltas.
- `slicefs gc` prints one new line, `store index: ...`. The lines and their meanings are in `docs/user/roots.md`.
- Measured with a test store and a backend that counts the requests: after one `slicefs gc`, the branch open of `mount --branch` made 6 requests. This was the same with about 100 packs and with about 5,000 packs. With no index, it made 109 and 5,010 requests. `root create` went from 117 and 5,018 requests to 19 and 22 to 24.
- The index does not contain a pack that an older binary wrote. Until the next index build, a branch open that needs an object of such a pack reads the table of each pack. The next `slicefs gc` builds a new index.

### Large chunks: uploads in the background

- A chunk of 1 MiB or more goes into a pack of its own. A write of such a chunk now returns when its pack is ready in memory. The writer uploads these packs on its own threads. A commit still returns only when each pack is durable.
- A budget of 32 MiB for each writer sets the number of these uploads at the same time: 32 uploads for 1 MiB chunks, 8 for 4 MiB chunks, 2 for 16 MiB chunks.
- The help of `--chunk-profile` (`store create`, `mount` and `rehash`) now says this: a profile with a MIN of 1024 KiB or more gives one object for each chunk.
- Measured: the first commit of 1 GiB, with 40 ms for each request, profile 256/1024/4096 against the default 4/8/32. With one writing thread, the large-chunk profile took 0.59 times the time of the default profile. With 4 threads, it took 1.40 times (range 1.02 to 1.73, 6 rounds). The target was below 1.5 times. With 4 threads, only some rounds met the target.

### Journal: one disk sync for many callers

- When several callers sync the write log at the same time, one disk sync now covers all of them (#716). A caller that comes during a disk sync waits for that sync. The next disk sync covers all the callers that wait.
- Before the next disk sync, the journal can wait a short time for the callers of the last sync to come back. The maximum wait is the smaller of two values: 2 ms, and one eighth of the mean time of a disk sync. One caller alone never waits.
- A failed disk sync fails each caller that waits for it.
- Measured on macOS (APFS), with 8 callers that each append and sync in a loop, median of 6 runs: 35.0 syncs/s before, and 126.2 syncs/s with the shared sync. In a second run, on a busier machine, the short wait increased the rate from 135.7 to 216.4 syncs/s. On Linux in Docker, the runs showed no gain and no loss.

### Bad copies: you can restore a damaged file

- A copy is one stored instance of an object in a pack.
- Before, you could delete a damaged file and copy it back from a backup, but a read of the new file still gave an I/O error. SliceFS found the object in the store, so it did not write the good bytes again (#719).
- Now a write does not use a copy that is known to be bad. It stores the bytes again. When a read finds a bad copy, it tries another copy of the object.
- `slicefs scrub` writes one record for each bad copy that it finds, in the folder `badcopy/` of the store. A mount reads these records when it starts. The garbage collector removes a record when the pack of the copy is gone.
- The garbage collector never keeps only the bad copy of a live object. Before it deletes a copy, it reads the copy that stays.
- The restore steps are in `docs/user/scrub.md`. Run scrub first. Then delete the damaged file, and copy it back. Use a mount of this release: `v2.6.0` and `v2.7.0` do not read the records.

### `slicefs report` and the user guide

- `slicefs report <store>` prints the facts for a bug report:
  - the version and the git commit;
  - the OS and the kernel;
  - the FUSE library and its version;
  - the store format and its flags;
  - the numbers of `slicefs stats`;
  - the options of each mount of the store on this machine.
- `--json` prints the same facts as one JSON object. The output has no file names, no file data and no user paths.
- The GitHub repository has a bug report form and a feature request form.
- New pages in `docs/user/`: `quick-start.md`, `commands.md` (the `--help` text of each command), `troubleshooting.md` and `reporting-bugs.md`. `docs/user/README.md` lists all pages.
- CI checks that `commands.md` is equal to `--help`. CI also checks that each message that `troubleshooting.md` quotes is in the source.

### `slicefs gc`: exit status 3

- When the index step fails in one or more rounds of the run, `slicefs gc` exits with status 3. It still prints its other lines first. The `store index:` line names the failed rounds.
- Damaged packs or missing live objects still give exit status 1.
- The collector of a mount does not change. A failed index step does not stop the mount, and the next round tries again.

### Fixes

- macOS: an unmount of a busy FUSE-T volume can fail. Then the unmount watcher could stop the FUSE-T server of that volume, and the mount did not work after that. The cause: during a failed unmount, the macOS mount table does not show the volume for a short time. Now the watcher accepts that a volume is gone only when the kernel list of mounts also does not have it. This fix also applies to a failed `slicefs unmount` of a busy mount.
- macOS: SliceFS now finds the FUSE-T server of a mount point by the exact mount point. Before, SliceFS could find the wrong server when the name of one mount point ended with a space and the name of another mount point.

### Changes for programs that embed SliceFS

Changes that can stop a build (crate `slicefs`, if no other crate is named):

- `signals::install`: the stop function is now `FnOnce(c_int)`, and it returns nothing. It runs one time, on its own thread. It prints its own lines (`signals::stop_text`, `signals::late_text`). In `v2.7.0`, it was `FnMut(c_int) -> bool`.
- `MountConfig` has a new field, `unmount_limit: Option<u64>` (seconds). `HostConfig` has a new field, `run_dir: Option<PathBuf>`. Add the fields to each struct literal, or use `..Default::default()`.
- `gc::run_gc` and `gc::gc_report` need `Sync` on the app. `App` is `Sync`.
- `storage-engine`: the trait method `LogHome::journal` takes two more arguments, a `storage::Gather` and a `JournalClock`.
- `storage-engine`: `Tuning`, `CollectOptions` and `Collected` have new public fields (see below). Add the fields to each struct literal, or use `..Default::default()`.
- `collector::ReaderCheck` now needs `Sync`.
- `backend::dir::STORE_DIRS` now has 11 names. The new names are `sindex` and `badcopy`.

New items:

- `ConfigBuilder::mount_unmount_limit(u64)`, `ConfigBuilder::run_dir` and `config::check_run_dir`. `ConfigBuilder::build` refuses a relative `run_dir`.
- `signals::stop_text` and `signals::late_text`: the lines of the first signal and of a late mount.
- `mount::start_with_lines`: the same as `mount::start`, but the mount writes its lines to a line sink.
- `gc::IndexStepFailed`: the error of `gc::run_gc` when the index step failed. The command changes it to exit status 3.
- The module `report`.
- `AppBuilder::share_dedup`, `backend::dir::probe_store` and `collector::run_rounds_checked`.
- `storage-engine`: `Tuning` has these new fields: `large_seals_in_flight`, `large_seal_bytes_in_flight`, `background_uploads`, `store_index`, `index_keys_max`, `index_page_cache`, `index_filter_disk` and `journal_gather`. `CollectOptions` has the `index_*` fields. `Collected` has new counts: `checked`, `bad_copies` and the `index_*` counts.

Changed behavior:

- A config that a program builds in code has no run folder. To get one store process for each `s3://` store, set `run_dir`.
- `mount::start` of a branch with no commit makes the first commit of the branch immediately.
- GC runs while two or more roots of one store are mounted.

### Known limits

This release removes two limits of the release before it:

- One mount for each store on one machine (#92).
- In Docker, a busy mount got no final commit at a stop (#608). Now it gets its final commit. For a store at a URL (`s3://`), read about the stop timeout in the section on `mount.unmount_limit`.

The other known limits stay. The full list is in `docs/user/limits.md`.
