# Troubleshooting

Find on this page the message that you see. Each section gives the message, what the message means and what to do. In a message, a word in angle brackets is a value of your system: `<store>` is the path of your store, `<mountpoint>` is the mount point, `<branch>` is a branch name, `<n>` is a number, `<name>` is the name of a feature flag, and `<release>` is a SliceFS release.

## A refused store format

This release reads and writes store format 11 only. When a command opens a store, the command checks the format of the store. A command refuses a store that it cannot read. Nothing in the store changes. See [Upgrade a store](upgrade.md) for the format policy.

### A store of an older format

```text
<store>: store format <n> is not supported: this SliceFS reads format 11, and no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).
```

```text
<store>: store format <n> in a FORMAT file is not supported: this SliceFS keeps the format in the store engine; no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).
```

An older SliceFS made the store. The second message is for a store from before the store engine: this store has a file `FORMAT` in the store directory. No tool converts the store. Mount the store with the release that made it. Copy the files out, then copy them into a new store. The steps are in [What to do with an older store](upgrade.md#what-to-do-with-an-older-store).

### A store of a newer format

```text
<store> was made by a newer SliceFS (store format <n>). This SliceFS reads store format 11 only.
```

A newer SliceFS made the store. Use that release, or a later release. For the format of a store, read [See the format of a store](upgrade.md#see-the-format-of-a-store).

### A feature that needs a newer release

```text
<store> uses the feature <name>, which needs SliceFS <release> or later. This SliceFS cannot open it.
```

The store has an `incompat` feature flag that this release does not know. Use SliceFS `<release>` or later. See [Feature flags](upgrade.md#feature-flags).

### A store that this release can only read

```text
Mounting read-only: <store> uses the feature <name>, which needs SliceFS <release> or later to write.
```

```text
<store> uses the feature <name>, which needs SliceFS <release> or later to write. This SliceFS can only read it.
```

The store has a `ro_compat` feature flag that this release does not know. A mount of the store is read-only, and the mount prints the first message. A command that writes gets the second message, and the command stops. To write to the store, use SliceFS `<release>` or later.

On such a store, the option `--hash` of a mount is refused:

```text
<store> can only be mounted read-only (feature <name> needs SliceFS <release> or later to write), so the option --hash is refused. A store has one hash for all its life.
```

### A write log that needs a newer release

```text
<store> has <n> request(s) in its write log. They must be replayed, but this SliceFS can only mount the store read-only (feature <name> needs SliceFS <release> or later). Mount it once with SliceFS <release> or later.
```

A crash of a mount left requests in the write log of the store. This release cannot replay the requests, because it can only read the store. Mount the store one time with SliceFS `<release>` or later. That mount replays the requests and commits them.
