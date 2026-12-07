# The old page about the ref registry

This page described the ref registry of an older store format. The registry is gone. A SliceFS ref is an engine name now: a branch is an engine branch, a tag is an engine tag, a pin is the tag `pin/<uuid>`, and a temp branch is the branch `tmp/<uuid>`.

- How refs are stored: [refs.md](refs.md).
- What the commands do: [roots.md](../user/roots.md).
- How refs, leases, holds and journals fit together: [refs-overview.md](../user/refs-overview.md).
