# Deferred items found during Phase 50

## 50-01 (2026-12-10)

- `safety / clippy-linux` and `safety / clippy-macos` fail on `develop` code:
  `error: very complex type used` (`clippy::type_complexity`, `-D warnings`) at
  `crates/storage-engine/src/collect.rs:863`
  (`each: &mut dyn FnMut(Space, &str, Option<&Commit>) -> Result<()>`).
  Not caused by plan 50-01 (no file under `crates/` changed). Safety does not run on push
  or PR, so it was not seen. Seen in run 48495522898 (full dry run on `feature/50-01-gates`).
  Needs a small fix (a `type` alias) before any dry run can end `success`.
  status: acknowledged
