# Report a bug

This page tells you how to report a bug in SliceFS. It tells you which facts to collect, how to keep the messages of a mount, and what not to paste. An issue on GitHub is public.

## Before you report

- Look for an open issue about the same problem in the [list of issues](https://github.com/o2alexanderfedin/slicefs/issues).
- Read [Troubleshooting](troubleshooting.md). It gives the messages of SliceFS, what they mean and what to do.

## Run slicefs report

Run `slicefs report` on the store that has the problem:

```sh
slicefs report <store>
```

If the problem is in a mount, run the command while the mount runs. Then the report also shows the options of that mount. The list of mounts shows each mount of the store on this machine that holds its lock in `ctl/`. This includes the first mount of the store process, each mount that joined it, and a `--read-only` mount alone. The line `mount.N.role` is `first`, `joined` or `alone`. The report does not name a mount point. These mounts are not in the list of mounts: a mount of a store that this release can only read, and a mount of a store on a file system with no file locks. The line `mounts.scope: locked-only` tells you this.

For the same facts as one JSON object, add `--json`:

```sh
slicefs report --json <store>
```

The report shows the SliceFS version and git commit, the OS and the kernel, the FUSE library and its version, the store format and flags, the numbers of `slicefs stats`, and the options of each mount of the store on this machine. It shows no file names, no file data, no paths, no branch, tag or pin names, no host name, no user name, and no values of variables. Thus you can paste the output into an issue. SliceFS has no telemetry: the command only prints, and it sends no data. For the full help text, see [`slicefs report`](commands.md#slicefs-report).

If your SliceFS has no `report` command (version 2.7 and older), give these facts: the output of `slicefs --version`, the OS and its version, and the FUSE-T or libfuse version.

## Keep the messages of a mount

`slicefs mount` writes its messages to its terminal (stdout and stderr). There is no log file. To keep the messages in a file, start the mount with a redirect:

```sh
slicefs mount --store ./store ./mnt > mount.log 2>&1
```

### The FUSE trace

For a problem with the calls to the file system, turn on the FUSE trace. Set `SLICEFS_FUSE_TRACE=1` in front of the mount command:

```sh
SLICEFS_FUSE_TRACE=1 slicefs mount --store ./store ./mnt > mount.log 2>&1
```

- For each FUSE request, the mount then prints an ENTRY line and an EXIT line on stderr.
- The mount reads the variable one time, at the first request. A value of `0` turns the trace off. Any other value, also an empty value, turns the trace on.
- The trace makes the mount slower, because each request writes to stderr under one global lock.
- The trace shows file names, for example in the `lookup` lines.

Set the variable only when you reproduce the problem. Then mount again without the variable.

## What not to paste

Messages and logs can show private data. Before you paste a message or a log, remove these items:

- The path of the store and the path of the mount point.
- The branch name. By default, the branch name is the host name of the machine.
- File names. The FUSE trace shows them.
- The values of variables and of the configuration file, for example S3 keys and the S3 endpoint.

Replace each private part with a word in angle brackets, for example `<path>` or `<file>`. The output of `slicefs report` has none of this data.

## Open the issue

Open a [new issue](https://github.com/o2alexanderfedin/slicefs/issues/new/choose) and select the bug report form. The form asks for these fields:

- **Output of slicefs report**: all of the output of `slicefs report <store>`.
- **Steps to reproduce**: the commands, one command on each line, from a new store or from the state where the problem starts.
- **Expected result**: what you expected SliceFS to do.
- **Actual result**: what SliceFS did, with the error text and the exit status.
- **Logs (optional)**: the messages of the mount process, and the FUSE trace if you have it.
- **Private data**: a checkbox. Select the checkbox after you remove the private data.
