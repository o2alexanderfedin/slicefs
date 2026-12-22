# Phase 57: Branch open at scale - Discussion Log

**Date:** 2026-12-18
**Mode:** autonomous smart discuss

## Index object

| Option | Chosen |
|---|---|
| Existing objects first; new object only with owner OK | |
| New index object is OK | |
| No new object at all | |
| Owner (free text): "think what will happen if we have the global or enterprise-size file system" | → analysis below |

Analysis given to the owner: at global size the full read, a snapshot per commit and branch + recent tags all fail (O(packs), O(store) per commit, or lost dedup of the branch's own big commit). Only a sharded, incremental store index keeps the open flat and keeps whole-store dedup.

| Option | Chosen |
|---|---|
| Index; run Phase 62 first | ✓ |
| Index now, measure later | |
| Stopgap only in v2.8 | |

## Dedup scope

| Option | Chosen |
|---|---|
| Branch + recent tags | |
| Whole store, as today | |
| You decide | ✓ (Claude: whole store, through the index) |

## Decided autonomously

[auto] [Upload slots] — Q: "How do large one-entry packs stop filling the 2 seals_in_flight slots?" → Selected: "A separate Tuning slot count for one-entry large packs, default from an A/B run" (reversible technical — decided autonomously: a Tuning field, no format change)
[auto] [Docs] — Q: "Where does the large-chunk rule go?" → Selected: "--chunk-profile help and store-create docs" (reversible technical — decided autonomously: text only)
[auto] [Tests] — Q: "How is BOPEN-01 proved?" → Selected: "Counting backend, about 100 vs about 5,000 packs" (reversible technical — decided autonomously: test code only)
[auto] [Scope] — Q: "Does the periodic refresh of a long writer change?" → Selected: "Uses the index when present, else the old refresh" (reversible technical — decided autonomously: internal call path)
