# The machine id

A mount holds its branch with a lease. A lease is a record in the store that names the writer of the branch. When a mount is killed, its lease stays in the store. The lease also stays when an unmount or a mount start leaves the write log for the next mount ([#849](https://github.com/o2alexanderfedin/slicefs/issues/849)). The next mount of the same branch must know that the old writer is dead. SliceFS keeps a proof of this in the lease. This page tells you what the machine id does in that proof and how to set it.

## What the machine id does

- A mount is killed (`kill -9`, or a crash of the daemon) on a machine that is still on. The next mount on that machine takes its branch at once. This needs no machine id.
- A machine restarts. The next mount takes its branch after one renew time (about 32 s with the default values). It does not wait 15 minutes. This needs the machine id, so that SliceFS knows that it is the same machine.
- Another machine writes the branch, or you use a copy of the store or of the journal folder. SliceFS cannot prove that the old writer is dead. The mount waits for the `expire` time (15 minutes by default). Or you use `--force-takeover`.

After a restart, the mount watches the branch for one renew time. A live writer can change the branch in that time. For example, a second machine that has the same machine id can do this. Then the mount stops with the message that a live writer holds the branch. It takes nothing.

## Where the id comes from

SliceFS looks in this order. It uses the first id that it finds.

1. The system. On Linux it is `/etc/machine-id` (or else `/var/lib/dbus/machine-id`). On macOS it is the platform UUID (a unique id of the hardware).
2. The file that `--machine-id-file PATH` names.
3. The file that the variable `SLICEFS_MACHINE_ID_FILE` names.
4. The file that the key `machine_id_file` of the configuration file names (see [config.md](config.md)).

The option wins over the variable, and the variable wins over the key. The system id wins over all of them. SliceFS checks the file also when the system id wins. A bad file stops the command in both cases. Many containers have no system machine id. For such a container, a takeover after a restart does not work until you set a file. A takeover after `kill -9` needs no id.

## The file

- The file holds 32 hex digits, as `/etc/machine-id` does. One newline at the end is allowed. An empty file is an error. The text `uninitialized` is an error. All zeros is an error. Any other text is an error. The command stops. It never ignores a bad file.
- The file must be outside the store. It must also be outside the journal folder (`--local-dir`, default `local` in the store). A copy of the store or of the journal folder must not carry the id. SliceFS checks the real paths and follows symbolic links. A file inside one of these folders stops the command.
- SliceFS never makes this file.
- Each machine needs its own value. If you copy one value to two machines, they look like one machine. After a restart, the mount then waits one renew time. It stops if the other machine is alive.

To make a file, use `systemd-machine-id-setup` on a host with systemd. Or write 16 random bytes as 32 hex digits to a file such as `/etc/slicefs/machine-id`:

```
mkdir -p /etc/slicefs
head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n' > /etc/slicefs/machine-id
slicefs --machine-id-file /etc/slicefs/machine-id mount --store /data/store /mnt/slicefs
```

## What the store keeps

The store keeps only keyed digests (BLAKE3). A digest is a fixed-size value that is made from the ids. Each digest is salted with the id of the store and the name of the branch. The store has no raw machine id, boot id, device number or inode number. It also has no raw id from your file. A digest from one store or one branch says nothing about another.

## The journal folder

The journal folder (`--local-dir`) must be on a local file system of the machine. The lock of the journal is a `flock`. A `flock` over NFS or SMB is not reliable.
