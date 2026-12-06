# The machine id

A mount holds its branch with a lease. When the mount is killed, the lease stays
in the store. The next mount of the same branch must know that the old writer is
dead. SliceFS keeps a proof of this in the lease. This page tells you what the
machine id does in that proof and how to set it.

## What the machine id does

- A mount that was killed (`kill -9`, a crash of the daemon) on a machine that
  is still on: the next mount on that machine takes its branch at once. This
  needs no machine id.
- A machine that restarted: the next mount takes its branch after one renew
  time (about 32 s with the default values), not after 15 minutes. This needs
  the machine id, so that SliceFS knows that it is the same machine.
- Another machine, or a copy of the store or of the journal folder: SliceFS
  cannot prove that the old writer is dead. The mount waits for the `expire`
  time (15 minutes by default), or you use `--force-takeover`.

While a mount waits after a restart, it watches the branch. If a live writer
changes the branch in that time (for example a second machine that has the same
machine id), the mount stops with the message that the branch is held by a live
writer. It takes nothing.

## Where the id comes from

SliceFS looks in this order and uses the first id that it finds:

1. The system: `/etc/machine-id` (else `/var/lib/dbus/machine-id`) on Linux, the
   platform UUID on macOS.
2. The file that `--machine-id-file PATH` names.
3. The file that the variable `SLICEFS_MACHINE_ID_FILE` names.

The option wins over the variable. The system id wins over both. Many
containers have no system machine id. Then a takeover after a restart does not
apply until you set a file. A takeover after `kill -9` needs no id.

## The file

- It holds 32 hex digits (as `/etc/machine-id`), and one newline at the end is
  allowed. An empty file, `uninitialized`, all zeros, or any other text is an
  error. The command stops. It never ignores a bad file.
- It must be outside the store and outside the journal folder (`--local-dir`,
  default `local` in the store). A copy of the store or of the journal folder
  must not carry the id. SliceFS checks the real paths, with symbolic links
  resolved. A file inside one of them stops the command.
- SliceFS never makes this file.
- Each machine needs its own value. If you copy one value to two machines, they
  look like one machine. A restart then waits one renew time, and the mount
  stops while the other machine is alive.

To make a file, use `systemd-machine-id-setup` on a host with systemd. Or write
16 random bytes as 32 hex digits to a file such as `/etc/slicefs/machine-id`:

```
mkdir -p /etc/slicefs
head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n' > /etc/slicefs/machine-id
slicefs --machine-id-file /etc/slicefs/machine-id mount --store /data/store /mnt/slicefs
```

## What the store keeps

The store keeps only keyed digests (BLAKE3). Each digest is salted with the id
of the store and the name of the branch. The store has no raw machine id, boot
id, device number or inode number, also not the id from your file. A digest
from one store or one branch says nothing about another.

## The journal folder

The journal folder (`--local-dir`) must be on a local file system of the
machine. The lock of the journal is a `flock`, and a `flock` over NFS or SMB is
not reliable.
