# Phase 53: deferred items

Found during 53-10. They are not caused by the seed flow. They are outside the files of that plan.

- `scripts/gc-memory/measure.sh` and `scripts/power-loss/powerloss.sh` run `slicefs rehash --to sha256 STORE` with one path. This build refuses that: "rehash writes a new store: give the path of the new store after the path of the source". The `rehash --dry-run` with one path still works.
- `scripts/gc-memory/measure.sh` `scrub_damaged` looks for `*.pack` files with the text `file N`. A format 11 store has `pack/<xx>/<id>` files with no `.pack` suffix, so the damage step finds 0 matches ("# plant: 0 matches").
- `scripts/pack-measure/seed-measure.sh` counts the files of `vt0/`, `packs/`, `segments/` and `index/`. A format 11 store has `pack/` and `snap/`, so these four columns are 0 and all files count as `other_files`.
- `slicefs rehash --dry-run` on a store with only a tag (no branch) fails: "no committed state found on the branch of STORE". After this phase a seed makes only a tag, so rehash needs a `root clone` first. The owner must decide if rehash must work on a store with tags only.
  status: acknowledged
