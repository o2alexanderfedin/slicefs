# Phase 39: brief for the fix round

One agent for each of `proto-a`, `proto-b`, `proto-c`. The same rules for all.

- Read `39-BRIEF.md`, `39-SUITE.md`, the review of your prototype
  (`39-REVIEW-a.md`, `-b.md` or `-c.md`), the facade text and PROPERTIES.md.
- Goal: no data loss, and all 28 properties Pass at small scale in the fault
  world (both crash models). Then the review findings that no property shows.
- Change only your own crate. All other crates are closed. A wrong property is
  reported, never weakened. Do not read another prototype or copy the stub.
- Order of work: lost or wrong data first, then a wrong error kind, then the
  rest. Fix the cause. Write a failing test first where the suite has no case.
- Do not match on test names, scale or world type. Do not disable or weaken
  one of your own tests; change one only when the rule it checks changed.
- The store must open with no local space (as on S3, where the log and the
  local space of the host are separate). Try this with the in-process server
  of `lab-s3-world --test gate` or an equal test in your crate, with no Docker.
- `open` must not give Ambiguous when nothing was published.
- Bounded memory, streamed uploads, no mmap, online GC. No whole file or whole
  index in memory.
- No measurement, no 1 GiB test, no full scale, no Docker.
- Equal time box: 2 hours of clock time. Stop at the end, also with Fails.
  Commit small steps. Report what is open; NotRun is not a Pass.
- `39-FIX-A.md`, `-B.md` or `-C.md`: start, end, lines of code before and after
  (the same count as in your first summary), each of the 28 properties with
  its result per crash model, each review finding with fixed / open / refuted
  and its test, and what was not run.
