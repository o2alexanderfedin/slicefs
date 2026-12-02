# Commits, refs and the ref registry

Status: store format 9, with the flag `incompat refs` in the header. The byte
layouts are in [store-format.md](store-format.md#commits-and-refs-store-format-9).
The commands are in [docs/user/roots.md](../user/roots.md).

## Commits

A commit object names a tree, its parents, a time, a node ID and a message.

## Refs

A ref names a commit: a branch, a tag, a pin or a temporary branch.

## The registry

The registry holds every ref of a store, in RAM, and each `RootUpdate`
record holds all of it.

## GC roots

One function gives the roots of every GC and of scrub.

## Locks

The store lock and the lock of each ref.

## Temporary refs and expiry

A temporary branch and a ref with an end time.

## Live operations

The root and pin commands on a mounted store go through the `ctl/` spool.

## Rehash and scrub

Rehash and scrub work on the head and on every ref.

## Crash tests

The tests that crash the store while refs change.

## Limits and later work

The caps, the soft limit and the work that is not done.
