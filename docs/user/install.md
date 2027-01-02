# Install SliceFS

This page tells how to install SliceFS from each channel of a release. The release files are on the [releases page](https://github.com/o2alexanderfedin/slicefs/releases). In the file names on this page, `vX.Y.Z` is the version of the release. Use the version of the release that you install. To build SliceFS from source, see [Build](../../README.md#build).

| Your system | Use |
|---|---|
| macOS 26 or later | [Homebrew](#homebrew), or the [macOS archive](#archives) |
| Debian or Ubuntu | the [.deb package](#deb-package-debian-and-ubuntu) |
| Fedora or a RHEL-like system | the [.rpm package](#rpm-package-fedora-and-rhel) |
| Any Linux host with Docker | the [Docker image](#docker-image) |
| Another Linux system | [Homebrew](#homebrew), or a [Linux archive](#archives) |

## Homebrew

The Homebrew formula is in the SliceFS repository. Add the repository as a tap with its full URL. Then install the fully qualified name.

The formula of a release goes into the branch `main` of the repository after the release is published. Until then, `brew install` installs the release that the formula on `main` names. When `main` has no formula, `brew install` fails.

### macOS

SliceFS on macOS needs FUSE-T 1.2 or later with its FSKit backend. Install FUSE-T first:

```
brew install --cask macos-fuse-t/cask/fuse-t
```

Then enable FUSE-T in System Settings > General > Login Items & Extensions > File System Extensions (see [Platforms](../../README.md#platforms)).

Then add the tap and install SliceFS:

```
brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs
brew install o2alexanderfedin/slicefs/slicefs
```

Without FUSE-T, the install fails and prints the cask command above. The Homebrew install does not need the `xattr` step of the macOS archive.

### Linux

On Linux, Homebrew installs the glibc build. Install `fuse3` from your distribution first: it gives the `fusermount3` tool. Then run the same two commands:

```
brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs
brew install o2alexanderfedin/slicefs/slicefs
```

The release tests install the formula on macOS arm64, macOS x86_64 and Linux x86_64. The test on Linux aarch64 is report only: it shows its result, but a failure does not stop the release.

## .deb package (Debian and Ubuntu)

Download `slicefs-vX.Y.Z-linux-x86_64.deb` (or `slicefs-vX.Y.Z-linux-aarch64.deb` on an ARM 64-bit host) from the releases page. Then install it:

```
sudo apt install ./slicefs-vX.Y.Z-linux-x86_64.deb
```

The package needs `fuse3` and glibc 2.34 or later. `apt` installs `fuse3` too. The release tests install the package on Debian 12, Ubuntu 22.04 and Ubuntu 24.04.

To remove it: `sudo apt remove slicefs`.

## .rpm package (Fedora and RHEL)

Download `slicefs-vX.Y.Z-linux-x86_64.rpm` (or `slicefs-vX.Y.Z-linux-aarch64.rpm` on an ARM 64-bit host) from the releases page. Then install it:

```
sudo dnf install ./slicefs-vX.Y.Z-linux-x86_64.rpm
```

The package needs `fuse3` and glibc 2.34 or later. `dnf` installs `fuse3` too. The release tests install the package on Fedora 45 and Rocky Linux 9.

To remove it: `sudo dnf remove slicefs`.

Each package installs `/usr/bin/slicefs`, the man pages and the shell completions for bash, zsh and fish.

## Docker image

The image is `ghcr.io/o2alexanderfedin/slicefs`, for `linux/amd64` and `linux/arm64`. It contains Debian slim, `fuse3` and the glibc build. The tag is the version of the release, for example `ghcr.io/o2alexanderfedin/slicefs:vX.Y.Z`. The entry point of the image is `slicefs`.

```
docker run --rm ghcr.io/o2alexanderfedin/slicefs:vX.Y.Z --version
```

### Give each command a branch

Without `--branch`, SliceFS uses the branch of this host. The name of this branch comes from the host name. Each container has a different host name. Thus, give `--branch NAME` (before the command) to each command. Or set the variable `SLICEFS_BRANCH` with `-e SLICEFS_BRANCH=NAME`. If you do not, a mount in a new container does not show the files of the last container.

### Make a store and mount it

Keep the store in a volume. This example makes a store, copies the host folder `files` into it as the tag `files-1`, and makes the branch `main` from the tag:

```
docker volume create slicefs-data
docker run --rm -v slicefs-data:/data ghcr.io/o2alexanderfedin/slicefs:vX.Y.Z store create /data/store
docker run --rm -v slicefs-data:/data -v "$PWD/files:/src:ro" ghcr.io/o2alexanderfedin/slicefs:vX.Y.Z seed /data/store /src --name files-1
docker run --rm -v slicefs-data:/data ghcr.io/o2alexanderfedin/slicefs:vX.Y.Z root clone /data/store files-1 --name main
```

A mount needs the FUSE device and the SYS_ADMIN capability: `--device /dev/fuse --cap-add SYS_ADMIN`.

```
docker run -d --name slicefs --device /dev/fuse --cap-add SYS_ADMIN -v slicefs-data:/data ghcr.io/o2alexanderfedin/slicefs:vX.Y.Z --branch main mount --store /data/store /mnt/slicefs
docker exec slicefs ls /mnt/slicefs
```

On a host with AppArmor (for example Ubuntu), also add `--security-opt apparmor=unconfined`. The mount without this option was tested only on a host kernel with no AppArmor.

The mount is in the container only. The host does not see it. Use the files with `docker exec`, or run your program in the same container.

### Stop the mount

Stop the container with `docker stop`:

```
docker stop slicefs
docker rm slicefs
```

`docker stop` sends SIGTERM. The mount then unmounts, makes a last commit, gives back the lease of the branch, prints `SliceFS unmounted.` and exits with code 0. If the store is busy, the mount tries again while pack uploads end. After the signal, the last commit gives up on a busy store when no pack upload ends for `mount.unmount_limit` (5 s by default), or for `mount.stall_limit` when that is less. Then the mount exits with code 75, and the next mount replays the write log. If the mount cannot store an open file for another reason, it exits with code 1. With the default WAL (write-ahead log) strategy, it makes no last commit, and the next mount replays the write log. The lease of the branch then stays in the store (see [The machine id](machine-id.md)). The section about `mount.stall_limit` in [Configuration](config.md) tells what each WAL strategy keeps.

Known limits:

- When a process has a file open in the mount, SIGTERM cannot unmount it immediately. The mount then waits up to 5 s (the key `mount.unmount_limit`, or the variable `SLICEFS_MOUNT_UNMOUNT_LIMIT` in the container). Then it removes the mount point with a lazy unmount, stops its FUSE session, makes the last commit, gives back the lease of the branch, prints `SliceFS unmounted.` and exits with code 0 (code 75 or code 1 if it cannot store an open file, as above). The limit also applies to the waits of the last commit for the store. These waits end when no pack upload ends for this time. But the whole stop can take more time than the limit. The stop is first the unmount wait (the limit plus 2 s), and then the last commit. At 5 s, a pack of 32 MiB must upload at about 6.4 MiB/s, or the last commit gives up (code 75; the next mount replays the write log). For a slower store, set a larger `mount.unmount_limit`. On a store in a folder, the last commit is normally fast, and the stop fits in the stop timeout of Docker (10 s by default). On a store at a URL (`s3://`), the last commit uploads the last pack. This can take more time. Then use a longer stop timeout, for example `docker stop -t 60`, or `stop_grace_period` in Docker Compose. If Docker kills the mount first, the writes that an fsync confirmed stay in the write log. The next mount of the branch replays them. The lease stays in the store (see [The machine id](machine-id.md)). The process with the open file gets I/O errors. In earlier releases, Docker killed the mount in this case, and the last commit was not made (see [#608](https://github.com/o2alexanderfedin/slicefs/issues/608)).
- Do not stop the mount with `slicefs unmount` from another process, for example `docker exec slicefs slicefs unmount /mnt/slicefs`. The mount point is removed, but the mount process does not exit and makes no last commit. See [#607](https://github.com/o2alexanderfedin/slicefs/issues/607).

Many containers have no machine id. To learn what this changes after a crash, see [The machine id](machine-id.md).

## Archives

Each archive has the `slicefs` binary, the man pages and the shell completions in one folder, `slicefs-vX.Y.Z-<platform>`.

| Archive | For |
|---|---|
| `slicefs-vX.Y.Z-linux-x86_64-gnu.tar.gz` | Linux x86_64, glibc build: use this Linux build |
| `slicefs-vX.Y.Z-linux-aarch64-gnu.tar.gz` | Linux aarch64, glibc build: use this Linux build |
| `slicefs-vX.Y.Z-linux-x86_64-musl.tar.gz` | Linux x86_64, static musl build: only Alpine or an older glibc |
| `slicefs-vX.Y.Z-linux-aarch64-musl.tar.gz` | Linux aarch64, static musl build: only Alpine or an older glibc |
| `slicefs-vX.Y.Z-macos-universal.tar.gz` | macOS 26 or later, arm64 and x86_64, not signed |

### Linux

Use the glibc build. It needs glibc 2.34 or later (the release notes give the value that the build measured). Use the musl build only on Alpine or on a host with an older glibc. The musl build is slower: with 2 workers, it reads at about 0.16 of the glibc speed. Each Linux build needs `fuse3` (`fusermount3`) and `/dev/fuse`.

```
tar -xzf slicefs-vX.Y.Z-linux-x86_64-gnu.tar.gz
sudo install -m 0755 slicefs-vX.Y.Z-linux-x86_64-gnu/slicefs /usr/local/bin/slicefs
```

### macOS

The macOS binary is not signed. When you download the archive with a web browser, macOS marks the binary as quarantined and does not start it. After you extract the archive, remove the quarantine attribute:

```
tar -xzf slicefs-vX.Y.Z-macos-universal.tar.gz
cd slicefs-vX.Y.Z-macos-universal
xattr -d com.apple.quarantine slicefs
```

To remove the attribute from all files of the folder, use `xattr -r -d com.apple.quarantine slicefs-vX.Y.Z-macos-universal` instead. The binary needs FUSE-T, as for [Homebrew on macOS](#macos).

## Verify the files

Put `SHA256SUMS` of the release in the folder of the files that you downloaded. When you downloaded all the files, check them:

```
sha256sum -c SHA256SUMS
```

On macOS, use `shasum -a 256 -c SHA256SUMS`.

When you downloaded only some of the files, add `--ignore-missing`. Without it, the check also needs the files that you did not download:

```
sha256sum --ignore-missing -c SHA256SUMS
```

On macOS, use `shasum -a 256 --ignore-missing -c SHA256SUMS`. The `sha256sum` of BusyBox (for example on Alpine) does not know `--ignore-missing`. There, check the line of your file only:

```
grep ' slicefs-vX.Y.Z-linux-x86_64-musl.tar.gz$' SHA256SUMS | sha256sum -c
```

Each file in `SHA256SUMS` has a build provenance attestation (a signed record of the workflow run that built the file). Check it with the GitHub CLI:

```
gh attestation verify slicefs-vX.Y.Z-linux-x86_64.deb -R o2alexanderfedin/slicefs
```

The steps that make the release files: [docs/design/release-pipeline.md](../design/release-pipeline.md).
