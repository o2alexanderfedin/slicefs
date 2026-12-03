# Phase 39: brief for the three prototypes

Base: the merged lab. Each prototype is one crate in `labs/storage-lab/crates/`:
`proto-a`, `proto-b`, `proto-c`. No prototype depends on another one.
The sketches are in `.planning/research/ARCHITECTURE.md` ("Three designs" and
"NVMe 2.0 fit", rules R1 to R10).

## Same rules for all three

- Own traits and types; then an adapter that implements `Candidate` and
  `Session` of the facade. The facade, world, devices, conformance, bench and
  stub crates are closed. A wrong property is reported, never weakened.
- Roles to cover: chunk and pack data; root log and write log (a local
  journal); temp and control files, with the local-only split in writing.
- D3 (head rule), D5, D6 (the host checks device results), D8 (local-only
  list), D9 (sync traits), bounded memory, streamed uploads, no mmap.
- All 19 properties run on the fault world at small scale. Local FS and the S3
  emulator run after their lanes are ready. NotRun is not a pass.
- `RULES.md` in the crate: for R1 to R10, the test or the code that shows it.
- No measurement (PREREG.md is not frozen). No tuning against bench numbers.
- Equal time box: one agent session each, about 2 hours. Record the start, the
  end and the lines of code.
- Do not copy the stub. The same author rules hold for all three.
