---
phase: 43-cleanup-docs-and-close-out
plan: 08
subsystem: docs
tags: [docs, store-format, af-plain, QUAL-05]
requires: [43-05, 43-06]
provides: [store-format.md as built at format 10]
affects: [docs/design/store-format.md, docs/design/limits.md, docs/design/metadata-maps.md]
tech-stack:
  added: []
  patterns: [fact rows checked by scripts/docs-check.py]
key-files:
  created: [.planning/phases/43-cleanup-docs-and-close-out/43-08-SUMMARY.md]
  modified: [docs/design/store-format.md, docs/design/limits.md, docs/design/metadata-maps.md]
decisions:
  - "Headings are named by what they hold: Header object, Metadata maps, Commits and refs"
  - "Header samples are real objects read from packs of stores made by slicefs seed"
metrics:
  duration: about 80 min
  completed: 2026-12-09
status: complete
actuals:
  tokens: 31710
  tasks: 3
  commits: 5
plan_head_before: 5987cc3542e83081c3bdb69a661a5a2874186df8
plan_head_after: 54ec115d362950b4896d8f4ea97cd8de425773c0
---

# Phase 43 Plan 08: store-format.md matches the code Summary

`docs/design/store-format.md` now describes store format 10 as built: the
header is one `K_FORMAT` object under the create-once tag `sys/format`, with
the incompat flags `refs` and `engine`. The page gives the grammar, the flags,
the read-only mode, the store lock, the request spool, the messages of
`header.rs`, real `stats` output, the metadata maps, the commit object and
the format policy. 436 fact rows tie each statement to a code line at the
execution base `642ea89a`.

## Fact check

Each row is a statement of a page and the line of the code at the execution base (`642ea89a`) that shows it.

| id | page | claim | source | token |
|---|---|---|---|---|
| 1 | docs/design/store-format.md | The code of the header is `crates/slicefs/src/header.rs` | `crates/slicefs/src/header.rs:1` | //! The store header: the text object under the create-once tag `sys/format`. |
| 2 | docs/design/store-format.md | The format is not frozen yet; a change of the format follows the policy of this page (the rule in KNOWN_FLAGS points here) | `crates/slicefs/src/header.rs:96` | /// a name here with the rule of docs/design/store-format.md. |
| 3 | docs/design/store-format.md | The store format of this build is 10 (FORMAT_NUMBER) | `crates/slicefs/src/header.rs:51` | pub const FORMAT_NUMBER: u32 = 10; |
| 4 | docs/design/store-format.md | The folders of the engine are STORE_DIRS in `crates/slicefs/src/backend/dir.rs` | `crates/slicefs/src/backend/dir.rs:15` | pub const STORE_DIRS: [&str; 8] = ["pack", "name", "lease", "gc", "branch", "moved", "temp", "local"]; |
| 5 | docs/design/store-format.md | local/ is the scratch space of the files of this machine | `crates/slicefs/src/backend/dir.rs:14` | /// `local` for its scratch space. |
| 6 | docs/design/store-format.md | The engine makes one lock file lock-<space> in the store directory (`crates/storage/src/shared_dir.rs`) | `crates/storage/src/shared_dir.rs:140` | let f = File::create(self.dir.join(format!("lock-{name}")))?; |
| 7 | docs/design/store-format.md | local/ is the default journal folder of `--local-dir` | `crates/slicefs-cli/src/cli.rs:92` | the branch). Default: `local` in the store directory. |
| 8 | docs/design/store-format.md | `--local-dir` holds the write log (the journal) of each branch on this machine | `crates/slicefs-cli/src/cli.rs:91` | /// The directory of this machine that holds the write log (the journal of |
| 9 | docs/design/store-format.md | ctl is the folder of the control files of a mount | `crates/slicefs/src/app.rs:164` | Location::Dir(dir) => dir.join("ctl"), |
| 10 | docs/design/store-format.md | A store s3://BUCKET/PREFIX has its ctl folder in the journal folder (`--local-dir`) | `crates/slicefs/src/app.rs:165` | Location::Url { .. } => self.journal_dir(at, local).join("ctl"), |
| 11 | docs/design/store-format.md | A store s3://BUCKET/PREFIX has no directory of its own and needs `--local-dir` | `crates/slicefs-cli/src/cli.rs:95` | /// `s3://BUCKET/PREFIX` has no directory of its own: it needs this option. |
| 12 | docs/design/store-format.md | The store lock of an S3 store is a file in the folder of the store in `--local-dir` | `crates/slicefs/src/header.rs:1047` | /// S3 store (it has no directory) the file `store.lock` in the folder of the |
| 13 | docs/design/store-format.md | The first line is slicefs-store 10 | `crates/slicefs/src/header.rs:53` | pub const FORMAT: &str = "slicefs-store 10 (engine store: header with feature flags, commits and refs)\n"; |
| 14 | docs/design/store-format.md | Every new header has the incompat flags refs and engine | `crates/slicefs/src/header.rs:131` | "{FORMAT}node {}\nincompat {REFS_FLAG} {REFS_RELEASE}\nincompat {ENGINE_FLAG} {ENGINE_RELEASE}\nhash {}\n", |
| 15 | docs/design/store-format.md | ENGINE_FLAG is engine | `crates/slicefs/src/header.rs:89` | pub const ENGINE_FLAG: &str = "engine"; |
| 16 | docs/design/store-format.md | ENGINE_RELEASE is v2.5 | `crates/slicefs/src/header.rs:92` | pub const ENGINE_RELEASE: &str = "v2.5"; |
| 17 | docs/design/store-format.md | A header with no engine flag is refused (M9) | `crates/slicefs/src/header.rs:775` | "a format 10 header needs the engine flag" |
| 18 | docs/design/store-format.md | An engine flag of another class is refused (M9) | `crates/slicefs/src/header.rs:777` | "the feature engine must be incompat" |
| 19 | docs/design/store-format.md | A format number below 10 gets M2 (msg_older) | `crates/slicefs/src/header.rs:678` | n if n < FORMAT_NUMBER => return Err(refuse(msg_older(store, n))), |
| 20 | docs/design/store-format.md | A directory with a FORMAT file gets M21 with the number of its first line | `crates/slicefs/src/header.rs:553` | Some(n) => msg_format_file(store, n), |
| 21 | docs/design/store-format.md | The FORMAT file is the header file of an older store | `crates/slicefs/src/header.rs:40` | /// The header file of an older store (format 9 and before, and the first |
| 22 | docs/design/store-format.md | The first line of the FORMAT file is read (at most 256 bytes) | `crates/slicefs/src/backend/dir.rs:21` | pub fn old_format_line(dir: &Path) -> std::io::Result<Option<Vec<u8>>> { |
| 23 | docs/design/store-format.md | No migration tool exists (the text of M2) | `crates/slicefs/src/header.rs:439` | this SliceFS reads format {known}, and no migration tool exists. |
| 24 | docs/design/store-format.md | Every open gives the hash and the chunk profile of the header to the engine front (`chunk_store::Options`) | `crates/slicefs/src/open.rs:66` | Options { hasher, profile: profile_of(header), read_only, zstd_level: DEFAULT_ZSTD_LEVEL, ..metadata::refs::options() } |
| 25 | docs/design/store-format.md | `--hash` with another hash than the store has is refused (M22, msg_hash_differs) | `crates/slicefs/src/content.rs:278` | Err(std::io::Error::other(header::msg_hash_differs(store, current.name(), new.name()))) |
| 26 | docs/design/store-format.md | One store has one hash for all its life | `crates/slicefs/src/content.rs:275` | // One store has one hash for all its life: the engine checks every object |
| 27 | docs/design/store-format.md | `--chunk-profile` with another profile is refused (M16) | `crates/slicefs/src/content.rs:77` | Some(want) if want != have => Err(std::io::Error::other(header::msg_profile_differs(store, have, want))), |
| 28 | docs/design/store-format.md | The profile of a store is fixed when the store is made | `crates/slicefs/src/content.rs:72` | /// of the parsed header `h` of `store`. The profile of a store is fixed |
| 29 | docs/design/store-format.md | slicefs rehash writes a copy with another hash or chunk profile | `crates/slicefs/src/rehash.rs:1` | //! `rehash` subcommand: write a copy of a store with another hash and/or |
| 30 | docs/design/store-format.md | The max chunk of a profile is at most 16 MiB (MAX_LIMIT) | `crates/object-core/src/lib.rs:94` | pub const MAX_LIMIT: u32 = 16 << 20; |
| 31 | docs/design/store-format.md | `--compression` sets the zstd level of new file data in a mount | `crates/slicefs-cli/src/cli.rs:205` | /// Compression of new file data in this mount: `zstd`, `zstd:LEVEL` |
| 32 | docs/design/store-format.md | The default of `--compression` is zstd:3 (DEFAULT_COMPRESSION) | `crates/slicefs-cli/src/cli.rs:26` | pub const DEFAULT_COMPRESSION: &str = "zstd:3"; |
| 33 | docs/design/store-format.md | The engine has no "no compression": none gives the default zstd level | `crates/slicefs-cli/src/cli.rs:207` | /// change at each mount. The engine has no "no compression": `none` |
| 34 | docs/design/store-format.md | none gives level 0 | `crates/slicefs/src/content.rs:339` | "off" => Ok(0), |
| 35 | docs/design/store-format.md | Level 0 is the default level of zstd (3) | `crates/chunk-store/src/engine.rs:31` | //! - The zstd level 0 is the default level of zstd (3), not "no compression". |
| 36 | docs/design/store-format.md | A command that sets no level writes with level 3 (DEFAULT_ZSTD_LEVEL) | `crates/slicefs/src/content.rs:322` | pub const DEFAULT_ZSTD_LEVEL: i32 = 3; |
| 37 | docs/design/store-format.md | `--cache-size` is accepted and has no effect | `crates/slicefs-cli/src/cli.rs:162` | /// Accepted for compatibility; it has no effect now (there is no read cache). |
| 38 | docs/design/store-format.md | The header is one engine object of kind K_FORMAT (10) | `crates/metadata/src/kinds.rs:52` | pub const K_FORMAT: u8 = 10; |
| 39 | docs/design/store-format.md | The create-once tag sys/format (FORMAT_TAG) names the header | `crates/slicefs/src/header.rs:45` | pub const FORMAT_TAG: &str = "sys/format"; |
| 40 | docs/design/store-format.md | There is no FORMAT file | `crates/slicefs/src/header.rs:4` | //! [`FORMAT_TAG`]. There is no `FORMAT` file. The id of the object is made |
| 41 | docs/design/store-format.md | The first byte of the ID names the hash; an open reads the tag first and sets the hash | `crates/slicefs/src/header.rs:5` | //! with the hash of the store, so its first byte (the tag byte of the id) |
| 42 | docs/design/store-format.md | The hash of the engine store is set from the tag byte before the object is read | `crates/slicefs/src/header.rs:605` | let hasher = hasher_by_tag(commit.root.tag()) |
| 43 | docs/design/store-format.md | A tag of another kind is refused (M24) | `crates/slicefs/src/header.rs:603` | return Err(refuse(msg_bad_format_object(label, &format!("its kind is {}, not {K_FORMAT}", commit.kind)))); |
| 44 | docs/design/store-format.md | A tag byte that names no known hash is refused (M24) | `crates/slicefs/src/header.rs:606` | refuse(msg_bad_format_object(label, &format!("the id tag byte {:#04x} names no hash that this SliceFS knows", commit.root.tag()))))?; |
| 45 | docs/design/store-format.md | The hash line must name the hash of the ID (M23); no hash line means blake3-256 | `crates/slicefs/src/header.rs:614` | l.strip_prefix("hash ")).unwrap_or(DEFAULT_HASHER.name()); |
| 46 | docs/design/store-format.md | A hash line that differs from the ID is refused with M23 | `crates/slicefs/src/header.rs:616` | return Err(refuse(msg_hash_id_differs(label, line, hasher.name()))); |
| 47 | docs/design/store-format.md | Each line of a new header ends with a line end | `crates/slicefs/src/header.rs:345` | /// The header text: the first line and every later line in its order, |
| 48 | docs/design/store-format.md | The header is at most 64 KiB (MAX_HEADER) | `crates/slicefs/src/header.rs:55` | pub const MAX_HEADER: usize = 64 * 1024; |
| 49 | docs/design/store-format.md | A larger object is refused (M10) | `crates/slicefs/src/header.rs:611` | return Err(refuse(msg_too_large(label))); |
| 50 | docs/design/store-format.md | An object that is not UTF-8 is refused (M12) | `crates/slicefs/src/header.rs:613` | std::io::Error::new(std::io::ErrorKind::InvalidData, msg_not_text(label)))?; |
| 51 | docs/design/store-format.md | The tag is made one time, so the header never changes | `crates/slicefs/src/header.rs:26` | //! A tag is made one time, so the header of a store never changes. A directory |
| 52 | docs/design/store-format.md | A second create looks at the tag first and changes nothing (M20) | `crates/slicefs/src/header.rs:1170` | Ok(_) => return Err(already_exists(label)), |
| 53 | docs/design/store-format.md | A create that loses a race gets NameTaken from the engine | `crates/slicefs/src/header.rs:1178` | Err(storage_engine::Error::NameTaken) => { |
| 54 | docs/design/store-format.md | The header is the first write of a new store: no tree is written before it | `crates/slicefs/src/header.rs:1147` | /// `hasher`. The first step of a new store: no tree is written before it. |
| 55 | docs/design/store-format.md | The open makes the store directory and the directories above it | `crates/slicefs/src/header.rs:1150` | // The open makes the directory of a directory store and the missing |
| 56 | docs/design/store-format.md | A read of a directory with no name/ finds no header and makes nothing | `crates/slicefs/src/backend/dir.rs:37` | pub fn has_names(dir: &Path) -> bool { |
| 57 | docs/design/store-format.md | A store with a tag or a branch but no header is refused (M1) | `crates/slicefs/src/header.rs:925` | None if has_data(app, store)? => return Err(refuse(msg_no_header(store))), |
| 58 | docs/design/store-format.md | Packs alone are no data; a crash between the pack and the publish of the tag leaves a new store | `crates/slicefs/src/header.rs:959` | /// through the engine, for every backend. Packs alone are no data: a crash |
| 59 | docs/design/store-format.md | The node ID is 16 random bytes made with the header | `crates/slicefs/src/header.rs:1136` | let node = crate::content::random_bytes::<16>()?; |
| 60 | docs/design/store-format.md | The random bytes come from /dev/urandom | `crates/slicefs/src/content.rs:130` | std::fs::File::open("/dev/urandom") |
| 61 | docs/design/store-format.md | Every commit object of the store carries the node ID | `crates/slicefs/src/header.rs:262` | /// `node <32 lowercase hex>`: the random ID of the store; every commit |
| 62 | docs/design/store-format.md | For sha256 the flag line comes right after the hash line | `crates/slicefs/src/header.rs:135` | if let Some(f) = hash_flag(hasher) { |
| 63 | docs/design/store-format.md | The release word of hash-sha256 is v2.3 | `crates/slicefs/src/header.rs:69` | pub const HASH_SHA256_RELEASE: &str = "v2.3"; |
| 64 | docs/design/store-format.md | A profile that is not 4/8/32 KiB adds the chunks line and ro_compat chunk-profile | `crates/slicefs/src/header.rs:140` | s.push_str(&format!("ro_compat {CHUNK_PROFILE_FLAG} {CHUNK_PROFILE_RELEASE}\n")); |
| 65 | docs/design/store-format.md | CHUNK_PROFILE_RELEASE is v2.3 | `crates/slicefs/src/header.rs:62` | pub const CHUNK_PROFILE_RELEASE: &str = "v2.3"; |
| 66 | docs/design/store-format.md | A salt adds the boundary-salt line and ro_compat boundary-salt | `crates/slicefs/src/header.rs:144` | s.push_str(&format!("ro_compat {BOUNDARY_SALT_FLAG} {BOUNDARY_SALT_RELEASE}\n")); |
| 67 | docs/design/store-format.md | BOUNDARY_SALT_RELEASE is v2.4 | `crates/slicefs/src/header.rs:77` | pub const BOUNDARY_SALT_RELEASE: &str = "v2.4"; |
| 68 | docs/design/store-format.md | The new store of slicefs rehash gets rehash-of <id>, the node ID of the source | `crates/slicefs/src/header.rs:153` | format!("{}rehash-of {}\n", marker_with_salt(hasher, profile, salt, node), node_hex(&node)) |
| 69 | docs/design/store-format.md | `seed --hash sha256` gives the hash of a new store | `crates/slicefs-cli/src/cli.rs:326` | /// Hash of the IDs of the objects of a new store (`blake3-256` or |
| 70 | docs/design/store-format.md | `seed --chunk-profile MIN/AVG/MAX` in KiB gives the profile | `crates/slicefs/src/content.rs:82` | /// Parse `--chunk-profile`: `MIN/AVG/MAX`, three whole numbers of KiB (for |
| 71 | docs/design/store-format.md | `seed --boundary-salt random` gives 32 random bytes; or 64 hex digits | `crates/slicefs/src/content.rs:118` | /// Parse `--boundary-salt`: `random`, or exactly 64 lowercase hex digits. |
| 72 | docs/design/store-format.md | The hidden option `--format-line` adds lines for the tests of unknown flags | `crates/slicefs/src/header.rs:907` | /// lines `lines` at the end of its header (the hidden option `--format-line` |
| 73 | docs/design/store-format.md | The whole text is parsed before the write, so a bad line makes no store | `crates/slicefs/src/header.rs:908` | /// of `seed`, for the tests of unknown flags). The salt is used only for the |
| 74 | docs/design/store-format.md | The flags of these lines do not refuse the seed that makes the store | `crates/slicefs/src/header.rs:937` | if made && !lines.is_empty() { |
| 75 | docs/design/store-format.md | seed into a store with a header and a branch is refused: salt and profile first (M18, M16), then the write check, then M20 | `crates/slicefs/src/seed.rs:111` | if crate::header::read(app, store_path)?.is_some() && has_branch(app, store_path)? { |
| 76 | docs/design/store-format.md | The order of the seed refusals | `crates/slicefs/src/seed.rs:108` | // then a header that this build may not write (M1, M5, M6w), then a store |
| 77 | docs/design/store-format.md | A store that has the header and no branch is a seed that a crash stopped | `crates/slicefs/src/seed.rs:109` | // that has a branch is refused (M20). A store that has the header and no |
| 78 | docs/design/store-format.md | M20 for seed is msg_store_exists | `crates/slicefs/src/seed.rs:27` | crate::header::msg_store_exists(store) |
| 79 | docs/design/store-format.md | The salt is an optional key of the boundary hash; no salt is the default | `crates/slicefs/src/content.rs:99` | /// `--boundary-salt` of `seed`: the per-store key of the boundary hash of |
| 80 | docs/design/store-format.md | An existing store refuses another salt (M18); never a rewrite | `crates/slicefs/src/content.rs:151` | _ => Err(std::io::Error::other(header::msg_salt_differs(store, have.is_some(), &want.to_string()))), |
| 81 | docs/design/store-format.md | Lines are split into words at each space | `crates/slicefs/src/header.rs:685` | let words: Vec<&str> = line.split(' ').collect(); |
| 82 | docs/design/store-format.md | The first line is slicefs-store and decimal digits; the free text is not read | `crates/slicefs/src/header.rs:833` | let rest = first.strip_prefix(b"slicefs-store ")?; |
| 83 | docs/design/store-format.md | A flag line has exactly three words | `crates/slicefs/src/header.rs:721` | !valid_release_bytes(words[2].as_bytes()) { |
| 84 | docs/design/store-format.md | The class words are compat, ro_compat and incompat | `crates/slicefs/src/header.rs:244` | b"ro_compat" => Some(Class::RoCompat), |
| 85 | docs/design/store-format.md | A node line is two words of 32 lowercase hex digits | `crates/slicefs/src/header.rs:697` | let node = if words.len() == 2 { parse_node_hex(words[1]) } else { None }; |
| 86 | docs/design/store-format.md | Any other line that starts with node is an error (bad node line) | `crates/slicefs/src/header.rs:698` | bad("bad node line") |
| 87 | docs/design/store-format.md | A hash line has exactly two words; at most one | `crates/slicefs/src/header.rs:687` | ("hash", _) if words.len() == 2 => { |
| 88 | docs/design/store-format.md | The chunks line has four words | `crates/slicefs/src/header.rs:801` | let [_, min, avg, max] = words else { return None }; |
| 89 | docs/design/store-format.md | Chunk sizes are powers of two | `crates/object-core/src/lib.rs:108` | if !(min.is_power_of_two() && avg.is_power_of_two() && max.is_power_of_two()) { |
| 90 | docs/design/store-format.md | Chunk sizes are min < avg < max | `crates/object-core/src/lib.rs:111` | if !(min < avg && avg < max) { |
| 91 | docs/design/store-format.md | The FastCDC minimums are min 64 B, avg 256 B, max 1 KiB | `crates/object-core/src/lib.rs:121` | return Err("below the fastcdc limits (min at least 64 B, avg at least 256 B, max at least 1 KiB)".to_string()); |
| 92 | docs/design/store-format.md | FastCDC must cut a run of zeros at max | `crates/object-core/src/lib.rs:127` | return Err("a run of zeros does not cut into chunks of the max size".to_string()); |
| 93 | docs/design/store-format.md | No chunks line means 4/8/32 KiB | `crates/object-core/src/lib.rs:87` | /// 4/8/32 KiB ([`CHUNK_MIN`], [`CHUNK_AVG`], [`CHUNK_MAX`]). |
| 94 | docs/design/store-format.md | The boundary-salt line has a 64-digit lowercase hex value | `crates/slicefs/src/header.rs:717` | let salt = if words.len() == 2 { parse_salt_hex(words[1]) } else { None }; |
| 95 | docs/design/store-format.md | The rehash-of line is two words with a node ID; at most one | `crates/slicefs/src/header.rs:705` | bad("bad rehash-of line") |
| 96 | docs/design/store-format.md | A second rehash-of line is an error | `crates/slicefs/src/header.rs:702` | return Err(bad("two rehash-of lines")); |
| 97 | docs/design/store-format.md | Any other line is an other line | `crates/slicefs/src/header.rs:730` | _ => Line::Other(line.to_string()), |
| 98 | docs/design/store-format.md | A flag name is 1 to 64 bytes of a-z, 0-9 and -, with no -- | `crates/slicefs/src/header.rs:816` | (1..=64).contains(&b.len()) |
| 99 | docs/design/store-format.md | A release is 1 to 32 visible ASCII bytes | `crates/slicefs/src/header.rs:826` | (1..=32).contains(&b.len()) && b.iter().all( |
| 100 | docs/design/store-format.md | A release is shown in messages, never compared | `crates/slicefs/src/header.rs:823` | /// A release: 1 to 32 visible ASCII bytes (no space). It is shown in |
| 101 | docs/design/store-format.md | A flag name occurs at most once | `crates/slicefs/src/header.rs:726` | return Err(bad(&format!("the feature {name} is listed twice"))); |
| 102 | docs/design/store-format.md | A hash name that this SliceFS does not know is refused | `crates/slicefs/src/open.rs:55` | pub fn hasher_of( |
| 103 | docs/design/store-format.md | Parse step 1: no first line form is M4 | `crates/slicefs/src/header.rs:675` | refuse(msg_unknown_format(store, first)))?; |
| 104 | docs/design/store-format.md | Parse step 1: above 10 is M3 | `crates/slicefs/src/header.rs:679` | n if n > FORMAT_NUMBER => return Err(refuse(msg_newer(store, n))), |
| 105 | docs/design/store-format.md | Another format can have any layout, so the other lines are not read | `crates/slicefs/src/header.rs:654` | /// above [`FORMAT_NUMBER`] is refused, and the other lines are not read |
| 106 | docs/design/store-format.md | Parse step 2: two hash lines stop the parse | `crates/slicefs/src/header.rs:689` | return Err(bad("two hash lines")); |
| 107 | docs/design/store-format.md | Parse step 2: a bad chunks line stops the parse | `crates/slicefs/src/header.rs:711` | bad("bad chunks line") |
| 108 | docs/design/store-format.md | Parse step 3: the chunks pair rules | `crates/slicefs/src/header.rs:740` | (Some(j), None) => return Err(bad_at(j, "chunks line with no chunk-profile flag")), |
| 109 | docs/design/store-format.md | Parse step 3: the boundary-salt pair rules | `crates/slicefs/src/header.rs:752` | (Some(j), None) => return Err(bad_at(j, "boundary-salt line with no boundary-salt flag")), |
| 110 | docs/design/store-format.md | Parse step 3: the node and refs pair; a header with neither | `crates/slicefs/src/header.rs:770` | (None, None) => return Err(refuse(msg_bad_line(store, 1, "a format 10 header needs a node line", first))), |
| 111 | docs/design/store-format.md | Parse step 3: refs must be incompat | `crates/slicefs/src/header.rs:768` | return Err(bad_at(j, "the feature refs must be incompat")); |
| 112 | docs/design/store-format.md | Parse step 3: hash sha256 needs the hash-sha256 flag | `crates/slicefs/src/header.rs:788` | (Some(j), None) => return Err(bad_at(j, "hash sha256 with no hash-sha256 flag")), |
| 113 | docs/design/store-format.md | Parse step 3: the hash-sha256 flag must be incompat; the flag alone is valid | `crates/slicefs/src/header.rs:789` | (_, Some(j)) if !matches!(&lines[j], Line::Flag(f) if f.class == Class::Incompat) => { |
| 114 | docs/design/store-format.md | Step 4: a rehash copy that is not done is refused (M25) | `crates/slicefs/src/header.rs:852` | if header.rehash_of().is_some() && !rehash_done(app, store)? { |
| 115 | docs/design/store-format.md | Step 5: the unknown flags are not in KNOWN_FLAGS | `crates/slicefs/src/header.rs:861` | KNOWN_FLAGS.contains(&f.name.as_str()) |
| 116 | docs/design/store-format.md | Step 5: an unknown incompat flag refuses (M5) | `crates/slicefs/src/header.rs:866` | msg_incompat(store, &f.name, &f.release)) |
| 117 | docs/design/store-format.md | Step 5: an unknown ro_compat flag gives read-only access | `crates/slicefs/src/header.rs:875` | return Ok(Access::ReadOnly((*flag).clone())); |
| 118 | docs/design/store-format.md | Step 6: with no unknown flag an other line is M9 unknown setting | `crates/slicefs/src/header.rs:883` | return Err(refuse(msg_bad_line(store, k, "unknown setting", text))); |
| 119 | docs/design/store-format.md | An other line is allowed next to an unknown flag | `crates/slicefs/src/header.rs:24` | //! allowed only next to an unknown flag (it belongs to that feature). |
| 120 | docs/design/store-format.md | seed checks the header as a write | `crates/slicefs/src/content.rs:263` | let opened = header::check_with_lines(app, store, Want::Write, new.unwrap_or(DEFAULT_HASHER), profile.unwrap_or(ChunkProfile::DEFAULT), new_salt, lines)?; |
| 121 | docs/design/store-format.md | gc checks the header as a write | `crates/slicefs/src/gc.rs:136` | crate::header::check(app, store_path, crate::header::Want::Write)?; |
| 122 | docs/design/store-format.md | A ref command that writes checks the header as a write | `crates/slicefs/src/open.rs:283` | let opened = header::check(app, store, if write { Want::Write } else { Want::Read })?; |
| 123 | docs/design/store-format.md | An unknown ro_compat flag refuses a write command (M6w) | `crates/slicefs/src/header.rs:873` | return Err(refuse(msg_ro_write(store, flag))); |
| 124 | docs/design/store-format.md | stats reads the header as a read | `crates/slicefs/src/stats.rs:241` | let opened = crate::header::check(app, store_path, crate::header::Want::Read)?; |
| 125 | docs/design/store-format.md | scrub reads the header as a read | `crates/slicefs/src/scrub.rs:473` | let opened = crate::header::check(app, store_path, crate::header::Want::Read)?; |
| 126 | docs/design/store-format.md | mount checks the header as a mount | `crates/slicefs/src/mount.rs:841` | let opened = header::check(app, store_path, header::Want::Mount)?; |
| 127 | docs/design/store-format.md | rehash reads its source, but refuses a source that this build may not write | `crates/slicefs/src/rehash.rs:294` | // A store that this build may not write is refused too, as before: its |
| 128 | docs/design/store-format.md | More than one unknown incompat flag: one M5 text for each | `crates/slicefs/src/header.rs:869` | return Err(refuse(incompat.join(" "))); |
| 129 | docs/design/store-format.md | More than one unknown ro_compat flag: the first one | `crates/slicefs/src/header.rs:871` | if let Some(flag) = unknown.iter().find( |
| 130 | docs/design/store-format.md | KNOWN_FLAGS has five flags | `crates/slicefs/src/header.rs:97` | pub const KNOWN_FLAGS: &[&str] = &[CHUNK_PROFILE_FLAG, HASH_SHA256_FLAG, BOUNDARY_SALT_FLAG, REFS_FLAG, ENGINE_FLAG]; |
| 131 | docs/design/store-format.md | chunk-profile is ro_compat: a build that does not know it reads but would write another profile | `crates/slicefs/src/header.rs:57` | an older build reads such a store, but |
| 132 | docs/design/store-format.md | hash-sha256 is incompat: SHA-256 IDs (tag 0x12) that an older build cannot verify | `crates/slicefs/src/header.rs:64` | /// (tag 0x12): an older build cannot verify them, so it must not open the |
| 133 | docs/design/store-format.md | hash-sha256 is the flag of the hash sha256 | `crates/slicefs/src/header.rs:102` | (hasher.tag() == chunk_store::hash::Sha256.tag()).then( |
| 134 | docs/design/store-format.md | A copy of rehash `--to` sha256 gets the flag in its first header | `crates/slicefs/src/header.rs:1190` | install_new(app, store, hasher, &marker_copy(hasher, profile, salt, node)) |
| 135 | docs/design/store-format.md | boundary-salt is ro_compat: a reader does not use the salt; a writer would cut with another rule | `crates/slicefs/src/header.rs:71` | /// `boundary-salt <hex>`): a build that does not know the flag can read the |
| 136 | docs/design/store-format.md | refs is incompat: a build that does not know refs would not see them and its GC would free what they keep | `crates/slicefs/src/header.rs:79` | /// goes with it): a build that does not know refs would not see them, and |
| 137 | docs/design/store-format.md | engine is incompat: objects in the engine spaces, not in the pack files of older formats | `crates/slicefs/src/header.rs:85` | /// The incompat flag of a store that keeps its objects in the engine spaces |
| 138 | docs/design/store-format.md | REFS_RELEASE is v2.5 | `crates/slicefs/src/header.rs:84` | pub const REFS_RELEASE: &str = "v2.5"; |
| 139 | docs/design/store-format.md | Add a flag name to KNOWN_FLAGS in header.rs | `crates/slicefs/src/header.rs:93` | /// The feature flags that this build knows (Phase 22: `chunk-profile`; |
| 140 | docs/design/store-format.md | A header is never rewritten, so a flag goes into the first header | `crates/slicefs/src/content.rs:285` | /// header that lacks the flag is an error: make a new store (`slicefs rehash` |
| 141 | docs/design/store-format.md | Read-only: `--chunk-profile` is checked first (M16) | `crates/slicefs/src/mount.rs:843` | crate::content::check_profile(store_path, opened.header.as_ref(), args.chunk_profile)?; |
| 142 | docs/design/store-format.md | Read-only: `--root` or `--commit` with `--temp` is refused | `crates/slicefs/src/mount.rs:847` | return Err("a mount of a ref (--root) or of a temporary branch (--commit --temp) needs a store that this release can write; mount a branch with --branch NAME".into()); |
| 143 | docs/design/store-format.md | Read-only: `--hash` is refused (M11) | `crates/slicefs/src/mount.rs:853` | return Err(header::msg_ro_hash(store_path, flag).into()); |
| 144 | docs/design/store-format.md | Read-only: `--follow-interval` that is not 0 is refused | `crates/slicefs/src/mount.rs:976` | if args.follow_interval_secs.is_some_and( |
| 145 | docs/design/store-format.md | Read-only: the shared store lock | `crates/slicefs/src/mount.rs:984` | let lock = header::lock_read_mount(app, store_path)?; |
| 146 | docs/design/store-format.md | Read-only: a reader of the head of the branch (`--branch`, default this host) | `crates/slicefs/src/mount.rs:383` | let (mut node_io, commit) = crate::open::store_io_read_branch(app, store_path, &branch)?; |
| 147 | docs/design/store-format.md | The reader takes no hold and writes no lease record | `crates/slicefs/src/open.rs:318` | /// The reader takes no hold (no lease record) and the store has no lease |
| 148 | docs/design/store-format.md | Read-only: requests in the write log that no commit covers refuse the mount (M7) | `crates/slicefs/src/mount.rs:404` | return Err(header::msg_log_pending(store_path, pending, flag).into()); |
| 149 | docs/design/store-format.md | This release cannot replay them | `crates/slicefs/src/mount.rs:387` | // A write log that a crash left has requests that this release cannot |
| 150 | docs/design/store-format.md | Read-only: M6 on stdout | `crates/slicefs/src/mount.rs:986` | println!("{}", header::msg_mount_read_only(store_path, flag)); |
| 151 | docs/design/store-format.md | Read-only: the line Chunk store: read-only. | `crates/slicefs/src/mount.rs:1017` | println!("Chunk store: read-only."); |
| 152 | docs/design/store-format.md | The mount has the FUSE RO option | `crates/slicefs/src/mount.rs:1007` | config.mount_options.push(MountOption::RO); |
| 153 | docs/design/store-format.md | No ctl folder and no request thread for a store that this release can only read | `crates/slicefs/src/mount.rs:993` | // thread. A store that this release can only read gets no server (F7): |
| 154 | docs/design/store-format.md | No collector thread for a mount that does not write | `crates/slicefs/src/mount.rs:1029` | let collector_store = if mount_writable && args.gc_interval_secs != 0 { Some(crate::open::collector_store(app, store_path)?) } else { None }; |
| 155 | docs/design/store-format.md | No flusher for a mount that does not write | `crates/slicefs/src/mount.rs:1062` | let flusher_fs = mount_writable.then( |
| 156 | docs/design/store-format.md | No commit timer for a mount that does not write | `crates/slicefs/src/mount.rs:1069` | let commit_timer = (mount_writable && args.commit_interval_secs > 0).then( |
| 157 | docs/design/store-format.md | No expiry pass for a mount that does not write | `crates/slicefs/src/mount.rs:1045` | // The expiry pass (PIN-02), after the recovery: each pin and each |
| 158 | docs/design/store-format.md | No commit at unmount in the read-only mode | `crates/slicefs/src/filesystem.rs:5833` | // The read-only daemon mode writes nothing. The kernel sends no |
| 159 | docs/design/store-format.md | The requests that change the store get EROFS (refuses_changes) | `crates/slicefs/src/filesystem.rs:1810` | Some(libc::EROFS) |
| 160 | docs/design/store-format.md | A backend may not honour RO, so the daemon does not rely on it | `crates/slicefs/src/handlers.rs:210` | // `O_TRUNC` gets EROFS (a backend may not honour the kernel `RO` option). |
| 161 | docs/design/store-format.md | An open with a write mode or O_TRUNC gets EROFS | `crates/slicefs/src/handlers.rs:211` | if (flags & libc::O_ACCMODE != libc::O_RDONLY |
| 162 | docs/design/store-format.md | setxattr checks the change refusal | `crates/slicefs/src/handlers.rs:336` | pub fn handle_setxattr_flags( |
| 163 | docs/design/store-format.md | removexattr checks the change refusal | `crates/slicefs/src/handlers.rs:355` | pub fn handle_removexattr( |
| 164 | docs/design/store-format.md | write checks the change refusal | `crates/slicefs/src/handlers.rs:401` | pub fn handle_write_admitted( |
| 165 | docs/design/store-format.md | create checks the change refusal | `crates/slicefs/src/handlers.rs:539` | pub fn handle_create_at( |
| 166 | docs/design/store-format.md | mkdir checks the change refusal | `crates/slicefs/src/handlers.rs:580` | pub fn handle_mkdir_at( |
| 167 | docs/design/store-format.md | mknod checks the change refusal | `crates/slicefs/src/handlers.rs:618` | pub fn handle_mknod_at( |
| 168 | docs/design/store-format.md | symlink checks the change refusal | `crates/slicefs/src/handlers.rs:653` | pub fn handle_symlink_at( |
| 169 | docs/design/store-format.md | link checks the change refusal | `crates/slicefs/src/handlers.rs:698` | pub fn handle_link( |
| 170 | docs/design/store-format.md | unlink checks the change refusal | `crates/slicefs/src/handlers.rs:716` | pub fn handle_unlink( |
| 171 | docs/design/store-format.md | rmdir checks the change refusal | `crates/slicefs/src/handlers.rs:733` | pub fn handle_rmdir( |
| 172 | docs/design/store-format.md | rename checks the change refusal | `crates/slicefs/src/handlers.rs:750` | pub fn handle_rename( |
| 173 | docs/design/store-format.md | setattr checks the change refusal | `crates/slicefs/src/handlers.rs:773` | pub fn handle_setattr( |
| 174 | docs/design/store-format.md | A tag or pin mount (`--root`) is a reader of its commit with a hold | `crates/slicefs/src/mount.rs:893` | // A tag or a pin: a reader of its commit (`Reader::open_tag` with a |
| 175 | docs/design/store-format.md | A mount with `--read-only` is a reader of the head commit of its branch with a hold, no lease and no journal | `crates/slicefs/src/mount.rs:875` | // The branch has no lease and no journal here: a reader of its |
| 176 | docs/design/store-format.md | A `--read-only` mount takes no ctl lock | `crates/slicefs/src/mount.rs:995` | // A read-only mount of a branch takes no `ctl/` lock either: it serves no |
| 177 | docs/design/store-format.md | Nothing is written but the hold | `crates/slicefs/src/open.rs:358` | /// branch has no lease and no journal here: nothing is written but the hold. |
| 178 | docs/design/store-format.md | The store lock is a flock of the store directory | `crates/slicefs/src/header.rs:1068` | return std::fs::File::open(store); |
| 179 | docs/design/store-format.md | An S3 store locks the file store.lock in its local folder | `crates/slicefs/src/header.rs:1071` | std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(home.join("store.lock")) |
| 180 | docs/design/store-format.md | That lock is a lock of this machine for this store | `crates/slicefs/src/header.rs:1049` | /// is then a lock of this machine for this store. |
| 181 | docs/design/store-format.md | It is the mark of a reader that holds nothing that the collector respects | `crates/slicefs/src/header.rs:993` | /// A shared `flock` on the store directory, held until the drop. It is the |
| 182 | docs/design/store-format.md | The readers are a read-only mount and the source of rehash | `crates/slicefs/src/header.rs:995` | /// read-only mount of a store that this release can only read, and the source |
| 183 | docs/design/store-format.md | rehash takes the shared lock of its source | `crates/slicefs/src/rehash.rs:291` | let _src_lock = header::lock_read_mount(app, src).map_err( |
| 184 | docs/design/store-format.md | A short retry of 250 ms | `crates/slicefs/src/header.rs:1033` | const LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(250); |
| 185 | docs/design/store-format.md | Many readers hold it together | `crates/slicefs/src/header.rs:1085` | /// the source of `rehash`. Many readers hold it together. |
| 186 | docs/design/store-format.md | It fences no writer: a writer has the lease of its branch | `crates/slicefs/src/header.rs:996` | /// of `rehash`. It fences no writer: a writer has the lease of its branch, and |
| 187 | docs/design/store-format.md | A reader of a tag or a pin has a hold; the collector respects both | `crates/slicefs/src/header.rs:1098` | /// its branch, and a reader of a tag or a pin has a hold of the engine: the |
| 188 | docs/design/store-format.md | gc looks for the mark (refuse_beside_readers) | `crates/slicefs/src/gc.rs:137` | crate::header::refuse_beside_readers(app, store_path)?; |
| 189 | docs/design/store-format.md | The collector thread of a mount (`--gc-interval`) looks for the mark | `crates/slicefs/src/mount.rs:781` | header::refuse_beside_readers(&app, &store)) |
| 190 | docs/design/store-format.md | The check takes the lock exclusive and drops it at once | `crates/slicefs/src/header.rs:1112` | /// now. Takes the exclusive lock and drops it at once. |
| 191 | docs/design/store-format.md | gc is refused (M27) | `crates/slicefs/src/header.rs:1105` | return Err(refuse(format!("{} is in use: a read-only mount or a rehash reads it and holds nothing that the collector respects. Wait until it ends, then run gc again.", store.display()))); |
| 192 | docs/design/store-format.md | The collector thread runs no round beside a reader and says so once | `crates/slicefs/src/collector.rs:142` | /// not run beside one, and the thread says so once. |
| 193 | docs/design/store-format.md | stats shows Mounted yes when the lock is held | `crates/slicefs/src/stats.rs:244` | let mounted = crate::header::store_lock_held(app, store_path) |
| 194 | docs/design/store-format.md | scrub shows Mounted yes when the lock is held | `crates/slicefs/src/scrub.rs:505` | let mut mounted = crate::header::store_lock_held(app, store_path); |
| 195 | docs/design/store-format.md | rehash takes no lock of the new store; a second run stops with the busy text of the lease | `crates/slicefs/src/rehash.rs:34` | //! It takes no lock of `<dst>`: the copy holds the lease of the branch of |
| 196 | docs/design/store-format.md | A flock belongs to the open handle; a child keeps a copy until its exec ends (2 s) | `crates/slicefs/src/header.rs:1011` | /// The child keeps that copy until its exec ends (on a busy host a spawn |
| 197 | docs/design/store-format.md | Each holder unlocks before it closes (`header::Flock`) | `crates/slicefs/src/header.rs:1017` | pub(crate) struct Flock(pub(crate) std::fs::File); |
| 198 | docs/design/store-format.md | The drop of Flock unlocks the file | `crates/slicefs/src/header.rs:1021` | let _ = self.0.unlock(); |
| 199 | docs/design/store-format.md | No flock on the file system: no lock | `crates/slicefs/src/header.rs:1078` | Err(std::fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Unsupported => Ok(Some(StoreLock { _dir: None })), |
| 200 | docs/design/store-format.md | The new store of rehash has rehash-of from its first write | `crates/slicefs/src/rehash.rs:42` | //! object under the tag `sys/format`) has the line `rehash-of <node of src>` |
| 201 | docs/design/store-format.md | Until sys/rehash-done exists every open is refused (M25) | `crates/slicefs/src/header.rs:49` | pub const REHASH_DONE_TAG: &str = "sys/rehash-done"; |
| 202 | docs/design/store-format.md | rehash makes the done tag last | `crates/slicefs/src/rehash.rs:70` | //! 5. The tag `sys/rehash-done`, made last (it is durable when it exists). |
| 203 | docs/design/store-format.md | rehash keeps its temp files in rehash-tmp of the new store directory | `crates/slicefs/src/content.rs:305` | pub const REHASH_TMP_DIR: &str = "rehash-tmp"; |
| 204 | docs/design/store-format.md | For an S3 store the temp folder is in the folder of the store in `--local-dir` | `crates/slicefs/src/content.rs:308` | /// store directory, and for an S3 store (it has no directory) in `home`, the |
| 205 | docs/design/store-format.md | rehash removes the folder at its end and on an error that is not a crash | `crates/slicefs/src/rehash.rs:79` | //! object or a failed read in `<src>`, a failed write) removes `rehash-tmp`; |
| 206 | docs/design/store-format.md | The map of `rehash --dry-run` goes to a new folder of TMPDIR | `crates/slicefs/src/rehash.rs:86` | //! the system temp dir (`TMPDIR`) that is removed at the end, so each shared |
| 207 | docs/design/store-format.md | ctl is the request spool of a mount (`crates/slicefs/src/ctl.rs`); only root commit asks a live mount | `crates/slicefs/src/ctl.rs:1` | //! The request spool of a mount (D17, LIVE-01): `root commit` asks a live |
| 208 | docs/design/store-format.md | The other ref commands need no mount | `crates/slicefs/src/ctl.rs:2` | //! mount through files in `<store>/ctl/`. The other ref commands need no mount |
| 209 | docs/design/store-format.md | A writable mount and a tag or pin mount of a writable store make ctl | `crates/slicefs/src/ctl.rs:28` | //! A mount start (a writable mount, and a tag or pin mount of a writable |
| 210 | docs/design/store-format.md | ctl has mode 0700 | `crates/slicefs/src/ctl.rs:162` | Err(e) if e.kind() == ErrorKind::NotFound => std::fs::DirBuilder::new().mode(0o700).create(&dir)?, |
| 211 | docs/design/store-format.md | A ctl that is not a directory refuses the mount | `crates/slicefs/src/ctl.rs:161` | Ok(_) => return Err(format!("{}/{CTL_DIR} is not a directory; remove it, then mount again", store.display()).into()), |
| 212 | docs/design/store-format.md | A ctl of another user refuses the mount | `crates/slicefs/src/ctl.rs:158` | check_owner(store, m.uid(), euid())?; |
| 213 | docs/design/store-format.md | A live mount that holds mounted.lock refuses the start | `crates/slicefs/src/ctl.rs:155` | refuse_live_mount(&dir, store)?; |
| 214 | docs/design/store-format.md | The mount removes every file except server.lock and mounted.lock | `crates/slicefs/src/ctl.rs:168` | entry.file_name() == MOUNTED_LOCK) && entry.file_type().is_ok_and( |
| 215 | docs/design/store-format.md | It takes both locks | `crates/slicefs/src/ctl.rs:183` | let mounted = take_lock(&dir, MOUNTED_LOCK, store)?; |
| 216 | docs/design/store-format.md | The open of a lock file follows no symlink | `crates/slicefs/src/ctl.rs:203` | .custom_flags(libc::O_NOFOLLOW) |
| 217 | docs/design/store-format.md | mounted.lock is held to the end of the stop; it fences no writer; it tells unmount and stats | `crates/slicefs/src/ctl.rs:23` | //! its branch). It is host-local and it fences no writer: the engine lease does |
| 218 | docs/design/store-format.md | The request thread holds an exclusive flock on server.lock for its whole life | `crates/slicefs/src/ctl.rs:16` | //! holds an exclusive `flock` on `ctl/server.lock` for its whole life; that |
| 219 | docs/design/store-format.md | A client tests it with one shared take, no retry, and never makes the file | `crates/slicefs/src/ctl.rs:539` | /// never makes it; one shared try, no retry. A store path that does not |
| 220 | docs/design/store-format.md | A request is one file named by a UUIDv7 | `crates/slicefs/src/ctl.rs:5` | //! A request is one file, named by a UUIDv7: |
| 221 | docs/design/store-format.md | The client writes <id>.req.tmp and renames it to <id>.req | `crates/slicefs/src/ctl.rs:6` | //! 1. the client writes `<id>.req.tmp` and renames it to `<id>.req`; |
| 222 | docs/design/store-format.md | The server claims it with a rename to <id>.running | `crates/slicefs/src/ctl.rs:7` | //! 2. the server claims it with a rename to `<id>.running` (one server, so |
| 223 | docs/design/store-format.md | A reply file is made new with mode 0600 | `crates/slicefs/src/ctl.rs:449` | OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(body)?; |
| 224 | docs/design/store-format.md | The client reads <id>.res and removes it | `crates/slicefs/src/ctl.rs:10` | //! 3. the client reads `<id>.res` and removes it. |
| 225 | docs/design/store-format.md | The body is JSON with schema 1 | `crates/slicefs/src/ctl.rs:75` | pub(crate) const SCHEMA: u32 = 1; |
| 226 | docs/design/store-format.md | The server reads at most 1 MiB (MAX_BODY) | `crates/slicefs/src/ctl.rs:73` | pub(crate) const MAX_BODY: u64 = 1 << 20; |
| 227 | docs/design/store-format.md | No reply is synced | `crates/slicefs/src/ctl.rs:12` | //! The body is JSON with `schema` 1. Both sides look every [`POLL`]. No |
| 228 | docs/design/store-format.md | A store that this release can only read makes no ctl | `crates/slicefs/src/ctl.rs:38` | //! release can only read writes nothing, so it makes no `ctl/` and starts no |
| 229 | docs/design/store-format.md | On a file system with no flock the server takes no lock | `crates/slicefs/src/ctl.rs:41` | //! On a file system with no `flock`, the server takes no lock, so no client |
| 230 | docs/design/store-format.md | M1 text | `crates/slicefs/src/header.rs:406` | format!("{store} has data but no store header (the tag sys/format is missing). This SliceFS does not open a store with no header.") |
| 231 | docs/design/store-format.md | M2 text | `crates/slicefs/src/header.rs:439` | format!("{store}: store format {n} is not supported: this SliceFS reads format {known}, and no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).") |
| 232 | docs/design/store-format.md | M3 text | `crates/slicefs/src/header.rs:451` | format!("{store} was made by a newer SliceFS (store format {n}). This SliceFS reads store format {known} only.") |
| 233 | docs/design/store-format.md | M4 text | `crates/slicefs/src/header.rs:456` | format!("{store}: unknown store format {line:?}") |
| 234 | docs/design/store-format.md | M4 for a FORMAT file with no number | `crates/slicefs/src/header.rs:554` | None => msg_unknown_format(store, &String::from_utf8_lossy(&line)), |
| 235 | docs/design/store-format.md | M5 text | `crates/slicefs/src/header.rs:461` | format!("{store} uses the feature {name}, which needs SliceFS {release} or later. This SliceFS cannot open it.") |
| 236 | docs/design/store-format.md | M6 text | `crates/slicefs/src/header.rs:467` | format!("Mounting read-only: {store} uses the feature {name}, which needs SliceFS {release} or later to write.") |
| 237 | docs/design/store-format.md | M6w text | `crates/slicefs/src/header.rs:474` | format!("{store} uses the feature {name}, which needs SliceFS {release} or later to write. This SliceFS can only read it.") |
| 238 | docs/design/store-format.md | M7 text | `crates/slicefs/src/header.rs:486` | format!("{store} has {n} request(s) in its write log. They must be replayed, but this SliceFS can only mount the store read-only (feature {name} needs SliceFS {release} or later). Mount it once with SliceFS {release} or later.") |
| 239 | docs/design/store-format.md | M9 text | `crates/slicefs/src/header.rs:517` | format!("{store}/FORMAT line {k}: {reason}: {line:?}") |
| 240 | docs/design/store-format.md | M10 text | `crates/slicefs/src/header.rs:522` | format!("{store}/FORMAT is larger than 64 KiB; it is not a SliceFS store header.") |
| 241 | docs/design/store-format.md | M11 text with `--hash` | `crates/slicefs/src/header.rs:480` | format!("{store} can only be mounted read-only (feature {name} needs SliceFS {release} or later to write), so --hash cannot change its write hash.") |
| 242 | docs/design/store-format.md | M12 text | `crates/slicefs/src/header.rs:527` | format!("{store}/FORMAT is not UTF-8 text; it is not a SliceFS store header.") |
| 243 | docs/design/store-format.md | M16 text with `--chunk-profile` | `crates/slicefs/src/header.rs:492` | format!("{store} has the chunk profile {have}; --chunk-profile {want} is another profile. The chunk profile of a store is fixed when the store is made.") |
| 244 | docs/design/store-format.md | M16 is checked by seed and mount (also read-only) | `crates/slicefs/src/content.rs:156` | /// ([`check_salt`], M18) and another profile ([`check_profile`], M16), against |
| 245 | docs/design/store-format.md | M18 text with `--boundary-salt` | `crates/slicefs/src/header.rs:506` | format!("{store} has {have}; --boundary-salt {want} is another salt. The boundary salt of a store is fixed when the store is made.") |
| 246 | docs/design/store-format.md | M18 is always refused for random on an existing store | `crates/slicefs/src/content.rs:143` | /// store is fixed when the store is made: `random` is never the salt of an |
| 247 | docs/design/store-format.md | M19 text | `crates/slicefs/src/header.rs:446` | format!("{store} was made by a development build of SliceFS (flat metadata maps). This SliceFS reads store format 10 only, and no migration tool exists. Copy the files into a new store with the steps in docs/user/upgrade.md.") |
| 248 | docs/design/store-format.md | M19 is the refusal of a mount whose root record fields are not prolly trees | `crates/slicefs/src/mount.rs:466` | MetaError::Corrupted(s) if s.starts_with(metadata::store::FLAT_MAPS_REFUSED) => { |
| 249 | docs/design/store-format.md | M20 text | `crates/slicefs/src/header.rs:420` | format!("{store}: the store exists: sys/format is there. A store is made one time: use a new directory.") |
| 250 | docs/design/store-format.md | M21 text | `crates/slicefs/src/header.rs:414` | format!("{store}: store format {n} in a FORMAT file is not supported: this SliceFS keeps the format in the store engine; no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).") |
| 251 | docs/design/store-format.md | M22 text with `--hash` and `slicefs rehash --to {want}` | `crates/slicefs/src/header.rs:498` | --hash {want} is another hash. The hash of a store is fixed when the store is made: copy the store with `slicefs rehash --to {want}`. |
| 252 | docs/design/store-format.md | M22 for mount comes from select_hash of the branch open | `crates/slicefs/src/mount.rs:228` | crate::content::select_hash(app, store_path, hash)?; |
| 253 | docs/design/store-format.md | M23 text | `crates/slicefs/src/header.rs:427` | format!("{store}: the header says hash {line}, but its object id is made with {id}. The store is damaged or was edited.") |
| 254 | docs/design/store-format.md | M24 text | `crates/slicefs/src/header.rs:432` | format!("{store}: the tag sys/format is not a store header: {what}") |
| 255 | docs/design/store-format.md | M25 text | `crates/slicefs/src/header.rs:512` | format!("the copy of rehash into {} is not done: run the same slicefs rehash command again", store.display()) |
| 256 | docs/design/store-format.md | M26 text | `crates/slicefs/src/header.rs:1090` | refuse(format!("{} is in use: a command that holds the store lock runs now. Run the command again when it ends.", store.display())) |
| 257 | docs/design/store-format.md | M28 text | `crates/slicefs/src/header.rs:932` | refuse(format!("{}: the tag sys/format is missing after its write", store.display())))? |
| 258 | docs/design/store-format.md | M29 text | `crates/slicefs/src/header.rs:952` | return Err(refuse(format!("{} is not a copy that slicefs rehash writes (its header has no rehash-of line)", store.display()))); |
| 259 | docs/design/store-format.md | M29 is the check of the copy that rehash opens | `crates/slicefs/src/open.rs:142` | let header = header::check_copy_target(app, store)?; |
| 260 | docs/design/store-format.md | M30 text | `crates/slicefs/src/header.rs:1135` | refuse(format!("the hash {} is not a hash that this SliceFS knows", hasher.name())))?; |
| 261 | docs/design/store-format.md | M16 have and want print as min/avg/max KiB, or B when not whole KiB | `crates/object-core/src/lib.rs:167` | /// `16/64/256 KiB` when each size is whole KiB, else `64/256/1024 B`. |
| 262 | docs/design/store-format.md | M18 have is a boundary salt or no boundary salt | `crates/slicefs/src/header.rs:505` | let have = if has_salt { "a boundary salt" } else { "no boundary salt" }; |
| 263 | docs/design/store-format.md | M9 line k: index j of lines is line j + 2 of the text | `crates/slicefs/src/header.rs:735` | // flag is ro_compat. Index `j` of `lines` is line `j + 2` of the text. |
| 264 | docs/design/store-format.md | M9 reason two node lines | `crates/slicefs/src/header.rs:695` | return Err(bad("two node lines")); |
| 265 | docs/design/store-format.md | M9 reason bad feature flag line | `crates/slicefs/src/header.rs:722` | return Err(bad("bad feature flag line")); |
| 266 | docs/design/store-format.md | M9 reason two chunks lines | `crates/slicefs/src/header.rs:709` | return Err(bad("two chunks lines")); |
| 267 | docs/design/store-format.md | M9 reason bad and two boundary-salt lines | `crates/slicefs/src/header.rs:715` | return Err(bad("two boundary-salt lines")); |
| 268 | docs/design/store-format.md | M9 reason bad boundary-salt line | `crates/slicefs/src/header.rs:718` | bad("bad boundary-salt line") |
| 269 | docs/design/store-format.md | M9 reason chunk-profile flag with no chunks line | `crates/slicefs/src/header.rs:741` | (None, Some(j)) => return Err(bad_at(j, "chunk-profile flag with no chunks line")), |
| 270 | docs/design/store-format.md | M9 reason the feature chunk-profile must be ro_compat | `crates/slicefs/src/header.rs:743` | return Err(bad_at(j, "the feature chunk-profile must be ro_compat")); |
| 271 | docs/design/store-format.md | M9 reason boundary-salt flag with no boundary-salt line | `crates/slicefs/src/header.rs:753` | (None, Some(j)) => return Err(bad_at(j, "boundary-salt flag with no boundary-salt line")), |
| 272 | docs/design/store-format.md | M9 reason the feature boundary-salt must be ro_compat | `crates/slicefs/src/header.rs:755` | return Err(bad_at(j, "the feature boundary-salt must be ro_compat")); |
| 273 | docs/design/store-format.md | M9 reason node line with no refs flag | `crates/slicefs/src/header.rs:765` | (Some(j), None) => return Err(bad_at(j, "node line with no refs flag")), |
| 274 | docs/design/store-format.md | M9 reason refs flag with no node line | `crates/slicefs/src/header.rs:766` | (None, Some(j)) => return Err(bad_at(j, "refs flag with no node line")), |
| 275 | docs/design/store-format.md | M9 reason the feature hash-sha256 must be incompat | `crates/slicefs/src/header.rs:790` | return Err(bad_at(j, "the feature hash-sha256 must be incompat")); |
| 276 | docs/design/store-format.md | Store not found text of a directory (content.rs) | `crates/slicefs/src/content.rs:54` | Err(format!("store not found at {}: no pack/, name/ or branch/ directory", store.display())) |
| 277 | docs/design/store-format.md | A FORMAT file makes a directory a store for this check | `crates/slicefs/src/backend/dir.rs:51` | ["pack", "name", "branch"].iter().any( |
| 278 | docs/design/store-format.md | rehash calls the store check | `crates/slicefs/src/rehash.rs:276` | content::require_store(app, src)?; |
| 279 | docs/design/store-format.md | scrub calls the store check | `crates/slicefs/src/scrub.rs:471` | crate::content::require_store(app, store_path)?; |
| 280 | docs/design/store-format.md | A ref command calls the store check | `crates/slicefs/src/open.rs:282` | crate::content::require_store(app, store).map_err(io::Error::other)?; |
| 281 | docs/design/store-format.md | Store not found text of an S3 store with no tag and no branch | `crates/slicefs/src/content.rs:45` | Ok(false) => Err(format!("store not found at {}: it has no tag and no branch", store.display())), |
| 282 | docs/design/store-format.md | Store not found text of a mount of a store with no header (mount.rs) | `crates/slicefs/src/mount.rs:186` | "store not found at {}: it has no header (the tag sys/format); make one with: slicefs seed", |
| 283 | docs/design/store-format.md | `slicefs stats --branch host-a` prints the header after Mounted | `crates/slicefs/src/stats.rs:325` | let _ = writeln!(o, "Mounted          : {}", if stats.mounted { "yes" } else { "no" }); |
| 284 | docs/design/store-format.md | Store format line, or none (no store header yet) | `crates/slicefs/src/stats.rs:328` | None => { let _ = writeln!(o, "Store format     : none (no store header yet)"); } |
| 285 | docs/design/store-format.md | Chunk profile line | `crates/slicefs/src/stats.rs:330` | let _ = writeln!(o, "Chunk profile    : {}", stats.chunk_profile); |
| 286 | docs/design/store-format.md | Chunk profile is 4/8/32 KiB with no chunks line, also with no header | `crates/slicefs/src/content.rs:68` | h.and_then(Header::chunk_profile).unwrap_or(ChunkProfile::DEFAULT) |
| 287 | docs/design/store-format.md | Feature flags in the order compat, ro_compat, incompat; known here or unknown here | `crates/slicefs/src/stats.rs:336` | let here = if flag.known { "known here" } else { "unknown here" }; |
| 288 | docs/design/store-format.md | The order of the classes in stats | `crates/slicefs/src/stats.rs:332` | let all = [("compat", &f.compat), ("ro_compat", &f.ro_compat), ("incompat", &f.incompat)]; |
| 289 | docs/design/store-format.md | The next lines start with 19 spaces | `crates/slicefs/src/stats.rs:338` | label = "                   "; |
| 290 | docs/design/store-format.md | Feature flags none | `crates/slicefs/src/stats.rs:342` | let _ = writeln!(o, "Feature flags    : none"); |
| 291 | docs/design/store-format.md | Access line | `crates/slicefs/src/stats.rs:344` | let _ = writeln!(o, "Access           : {}", stats.access); |
| 292 | docs/design/store-format.md | Access is read-write, or read-only for an unknown ro_compat flag | `crates/slicefs/src/stats.rs:118` | /// `read-write`, or `read-only` (an unknown ro_compat flag) for this SliceFS. |
| 293 | docs/design/store-format.md | Mounted: a mount of the store runs on this machine (mounted.lock) | `crates/slicefs/src/ctl.rs:24` | //! that. It tells `unmount` and `stats` that a mount of this store still runs |
| 294 | docs/design/store-format.md | The stats read writes nothing | `crates/slicefs/src/stats.rs:225` | /// The statistics of the store at `store_path` (read only: writes nothing). |
| 295 | docs/design/store-format.md | With `--json` the format is null for an empty store with no header | `crates/slicefs/src/stats.rs:108` | /// The store format number of the header; `None` (JSON `null`) for an |
| 296 | docs/design/store-format.md | The JSON flags are three lists with name, release and known | `crates/slicefs/src/stats.rs:138` | pub struct FlagSets { |
| 297 | docs/design/store-format.md | The JSON chunk_profile has min, avg and max in bytes | `crates/slicefs/src/stats.rs:122` | /// The FastCDC chunk sizes of the store in bytes; 4096/8192/32768 when the |
| 298 | docs/design/store-format.md | `--json` gives structured JSON | `crates/slicefs-cli/src/cli.rs:80` | /// Output structured JSON instead of human-readable text |
| 299 | docs/design/store-format.md | The code of the maps is `crates/prolly` | `crates/prolly/src/node.rs:1` | //! The node byte format, part of store format 8 (`docs/design/store-format.md`). |
| 300 | docs/design/store-format.md | The layout runs are `scripts/prolly-bench/layout.sh` | `scripts/prolly-bench/layout.sh:4` | # three configs of L / NODE_MAX. One process per row, each with a time limit; |
| 301 | docs/design/store-format.md | The rules of the runs are in `scripts/prolly-bench/decide.py` | `scripts/prolly-bench/decide.py:9` | DIR holds layout.csv, shape.csv and checks.txt (written by layout.sh). |
| 302 | docs/design/store-format.md | The verdict of the runs is layout a, L 8192, NODE_MAX 16384 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:85` | verdict layout=a l=8192 node_max=16384 |
| 303 | docs/design/store-format.md | Counts come from the counts of the internal entries (leaf entries under the child) | `crates/prolly/src/node.rs:7` | //! child), child `ObjectId` (`ID_LEN` bytes), subtree entry count `u64` LE. |
| 304 | docs/design/store-format.md | Counts come from the root record (inode_count, logical_bytes) | `crates/metadata/src/store.rs:84` | pub const INODE_COUNT: usize = LOGICAL_BYTES + 8; |
| 305 | docs/design/store-format.md | No whole map is in RAM | `crates/metadata/src/pmap.rs:7` | //! of `store::Live`. No whole map is in RAM: reads go to the overlay and |
| 306 | docs/design/store-format.md | The five maps of the root record, each with its own tree | `crates/metadata/src/kinds.rs:20` | the five map roots: inode (7), dir (8), manifest (4), xattr (6), refcount (5), in the order of the record |
| 307 | docs/design/store-format.md | The inode record encoding is `crates/metadata/src/inode.rs` (serialize_inode) | `crates/metadata/src/inode.rs:30` | pub fn serialize_inode(meta: &InodeMeta) -> Vec<u8> { |
| 308 | docs/design/store-format.md | The inode record is 56 or 72 bytes, little endian | `crates/metadata/src/inode.rs:10` | /// Serialize `InodeMeta` to a little-endian buffer of 56 or 72 bytes. |
| 309 | docs/design/store-format.md | Another length of an inode record is corrupt | `crates/metadata/src/inode.rs:54` | if buf.len() != 56 && buf.len() != 72 { |
| 310 | docs/design/store-format.md | The 72-byte form only when rdev or atime is not zero | `crates/metadata/src/inode.rs:42` | if meta.rdev != 0 |
| 311 | docs/design/store-format.md | The inode fields in their order (ino, mode, uid, gid, nlinks, size, mtime, ctime) | `crates/metadata/src/inode.rs:36` | buf.extend_from_slice(&meta.nlinks.to_le_bytes()); |
| 312 | docs/design/store-format.md | The extension fields rdev, atime_sec, atime_nsec at 56..72 | `crates/metadata/src/inode.rs:24` | ///   [56..60] rdev       u32  (4 bytes) |
| 313 | docs/design/store-format.md | The dir key is the directory ino big endian and the name bytes; name 1 to 255 bytes, key at most 263 bytes | `crates/metadata/src/dirent.rs:5` | //!   name bytes (UTF-8, 1 to 255 bytes, so a key is at most 263 bytes). The |
| 314 | docs/design/store-format.md | The dir value is 9 bytes: child ino little endian and the DT type | `crates/metadata/src/dirent.rs:8` | //! - **Value:** 9 bytes: the child inode number (8 bytes, little endian), |
| 315 | docs/design/store-format.md | The type is the Linux DT number, 0 when the child had no inode | `crates/metadata/src/dirent.rs:9` | //!   then the file type of the child ([`kind_of`]: the Linux `DT_*` number, |
| 316 | docs/design/store-format.md | The type of a directory is 4 | `crates/metadata/src/dirent.rs:24` | pub(crate) const KIND_DIR: u8 = 4; |
| 317 | docs/design/store-format.md | The entries of one directory are one key range, in name byte order | `crates/metadata/src/dirent.rs:6` | //!   names of one directory are the key range `dir BE .. (dir + 1) BE` |
| 318 | docs/design/store-format.md | Every directory has . and ..; an empty directory has two entries; is_dir is one read of . | `crates/metadata/src/dirent.rs:12` | //! Every directory has the entries `.` (itself) and `..` (its parent), so |
| 319 | docs/design/store-format.md | The root's .. is 1 | `crates/metadata/src/store.rs:441` | dirs.write(entry_key(1, name), Some(DirValue { ino: 1, kind: KIND_DIR })); |
| 320 | docs/design/store-format.md | A hard link is one more entry with the same child | `crates/metadata/src/dirent.rs:14` | //! hard link is one more entry: another name with the same child. |
| 321 | docs/design/store-format.md | The xattr name is 1 to 255 bytes (XATTR_NAME_MAX) | `crates/metadata/src/xattr.rs:34` | pub const XATTR_NAME_MAX: usize = 255; |
| 322 | docs/design/store-format.md | Tag 0 is the inline value | `crates/metadata/src/xattr.rs:37` | pub const TAG_INLINE: u8 = 0; |
| 323 | docs/design/store-format.md | Tag 1 is the 33-byte ObjectKey of a spilled value | `crates/metadata/src/xattr.rs:39` | pub const TAG_SPILLED: u8 = 1; |
| 324 | docs/design/store-format.md | The inline overhead is 4 + 8 + 1 bytes | `crates/metadata/src/xattr.rs:43` | pub const XATTR_ENTRY_OVERHEAD: usize = 4 + 8 + 1; |
| 325 | docs/design/store-format.md | Inline when the leaf entry fits MAX_ENTRY | `crates/metadata/src/xattr.rs:62` | <= prolly::MAX_ENTRY |
| 326 | docs/design/store-format.md | The collector reaches a spilled value through the xattr tree | `crates/metadata/src/kinds.rs:23` | a prolly node of the xattr map |
| 327 | docs/design/store-format.md | The refcounts value is a u64 little endian | `crates/metadata/src/pmap.rs:130` | impl TreeValue for u64 { |
| 328 | docs/design/store-format.md | The manifest_data value is the 33-byte key of the manifest of the file (KEY_BYTES) | `crates/slicefs-traits/src/key.rs:10` | pub const KEY_BYTES: usize = TAG_BYTES + DIGEST_BYTES; |
| 329 | docs/design/store-format.md | Layout b and c fail the node rule at 1,000,000,000 inodes; no layout qualified | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:56` | rule layout_choice=a qualified=none |
| 330 | docs/design/store-format.md | Layout b: nodes ratio 0.681 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:48` | rule layout=b nodes_ratio measured=0.6813 max=0.8 pass |
| 331 | docs/design/store-format.md | Layout b: CPU ratio 0.825 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:49` | rule layout=b cpu_ratio measured=0.8251 max=1.25 pass |
| 332 | docs/design/store-format.md | Layout b: bytes ratio 0.912 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:50` | rule layout=b bytes_ratio measured=0.912 max=1.1 pass |
| 333 | docs/design/store-format.md | Layout b: 48,922,745 nodes at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:44` | nodes_1b layout=b l=4096 node_max=16384 nodes=48922745 |
| 334 | docs/design/store-format.md | Layout c: nodes ratio 0.700 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:52` | rule layout=c nodes_ratio measured=0.6997 max=0.8 pass |
| 335 | docs/design/store-format.md | Layout c: CPU ratio 0.948 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:53` | rule layout=c cpu_ratio measured=0.9475 max=1.25 pass |
| 336 | docs/design/store-format.md | Layout c: bytes ratio 0.906 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:54` | rule layout=c bytes_ratio measured=0.9059 max=1.1 pass |
| 337 | docs/design/store-format.md | Layout c: 48,428,987 nodes at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:47` | nodes_1b layout=c l=4096 node_max=16384 nodes=48428987 |
| 338 | docs/design/store-format.md | Layout a at the base config: 47,291,816 nodes at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:42` | nodes_1b layout=a l=4096 node_max=16384 nodes=47291816 |
| 339 | docs/design/store-format.md | The refcount signal comes from the synthetic rows only (2 refcount keys per file) | `scripts/prolly-bench/README.md:387` | the synthetic rows, which carry 2 refcount keys per file. |
| 340 | docs/design/store-format.md | The root record has 197 bytes | `crates/metadata/src/store.rs:85` | /// Total size in bytes (197 with 33-byte keys). |
| 341 | docs/design/store-format.md | The root record offsets (ROOT_DIR_INO, NEXT_INO, the five maps, LOGICAL_BYTES) | `crates/metadata/src/store.rs:83` | pub const LOGICAL_BYTES: usize = REFCOUNTS + D; |
| 342 | docs/design/store-format.md | The root record is one object of kind K_ROOT | `crates/metadata/src/kinds.rs:38` | pub const K_ROOT: u8 = 3; |
| 343 | docs/design/store-format.md | The commit names its root record (tree) | `crates/metadata/src/kinds.rs:19` | a commit (`slicefs-commit-v1`), one object |
| 344 | docs/design/store-format.md | At load each map field must start with the node magic | `crates/metadata/src/store.rs:2141` | if !node.starts_with(&prolly::NODE_MAGIC) { |
| 345 | docs/design/store-format.md | A record of another size is refused | `crates/metadata/src/store.rs:3245` | assert!(matches!(&r, Err(MetaError::Corrupted(m)) if m.contains("expected 197 bytes, got 230"))); |
| 346 | docs/design/store-format.md | A field that is not a tree root is refused (FLAT_MAPS_REFUSED, M19 at mount) | `crates/metadata/src/store.rs:2124` | pub const FLAT_MAPS_REFUSED: &str = "root record: the metadata maps are not prolly trees"; |
| 347 | docs/design/store-format.md | The node magic is SPT1 | `crates/prolly/src/lib.rs:182` | pub const NODE_MAGIC: [u8; 4] = *b"SPT1"; |
| 348 | docs/design/store-format.md | The node header: magic, rule version, level, entry count u32 LE | `crates/prolly/src/node.rs:3` | //! Header: `NODE_MAGIC` (4 bytes), rule version `u8` (`RULE_VERSION`), |
| 349 | docs/design/store-format.md | The leaf entry: key length u16, value length u16, key, value | `crates/prolly/src/node.rs:5` | //! Leaf entry (level 0): klen `u16` LE, vlen `u16` LE, key, value. |
| 350 | docs/design/store-format.md | The internal entry: key length, last key of the child, child ObjectId | `crates/prolly/src/node.rs:6` | //! Internal entry (level > 0): klen `u16` LE, key (the last key of the |
| 351 | docs/design/store-format.md | A reader checks the magic | `crates/prolly/src/node.rs:156` | return Err(corrupt("wrong magic")); |
| 352 | docs/design/store-format.md | A reader checks the rule version | `crates/prolly/src/node.rs:158` | if bytes[4] != RULE_VERSION { |
| 353 | docs/design/store-format.md | Keys are strictly ascending | `crates/prolly/src/node.rs:186` | return Err(corrupt("keys not strictly ascending")); |
| 354 | docs/design/store-format.md | A reader accepts nodes up to MAX_NODE_MAX | `crates/prolly/src/lib.rs:215` | pub const READ: Config = Config { node_max: MAX_NODE_MAX, ..Config::DEFAULT }; |
| 355 | docs/design/store-format.md | An internal node never ends after its first entry | `crates/prolly/src/rule.rs:110` | // An internal node never ends after its first entry. |
| 356 | docs/design/store-format.md | The forced cut is after NODE_MAX - MAX_ENTRY | `crates/prolly/src/rule.rs:115` | if self.size > cfg.force_at() { |
| 357 | docs/design/store-format.md | force_at is node_max - max_entry | `crates/prolly/src/lib.rs:272` | self.node_max - self.max_entry |
| 358 | docs/design/store-format.md | Below NODE_MIN the node does not end | `crates/prolly/src/rule.rs:118` | if self.size < cfg.node_min() { |
| 359 | docs/design/store-format.md | Else the node ends iff h is below the threshold | `crates/prolly/src/rule.rs:125` | (hash as u64) < threshold(cfg, before, self.size) |
| 360 | docs/design/store-format.md | The size counts the header | `crates/prolly/src/rule.rs:101` | Self { size: NODE_HEADER, count: 0 } |
| 361 | docs/design/store-format.md | T = 2^32 - E(delta), delta in 128-bit integers | `crates/prolly/src/rule.rs:80` | (1u64 << 32) - exp_neg_fp(delta) |
| 362 | docs/design/store-format.md | delta = ((after^4 - before^4) << 32) / L^4 | `crates/prolly/src/rule.rs:77` | let num = p4(after).saturating_sub(p4(before)) << 32; |
| 363 | docs/design/store-format.md | From 23 on E is 0 | `crates/prolly/src/rule.rs:51` | if int >= EXP_INT.len() { |
| 364 | docs/design/store-format.md | j is the top 10 bits of the fraction, r the low 22 bits | `crates/prolly/src/rule.rs:56` | let r = frac & ((1 << 22) - 1); |
| 365 | docs/design/store-format.md | frac = F[j] - (((F[j] - F[j+1]) * r) >> 22) | `crates/prolly/src/rule.rs:59` | let f = lo - (((lo - hi) * r) >> 22); |
| 366 | docs/design/store-format.md | E = (I[i] * frac) >> 32 in 128 bits | `crates/prolly/src/rule.rs:61` | ((EXP_INT[int] as u128 * f as u128) >> 32) as u64 |
| 367 | docs/design/store-format.md | The table I has 23 values (i = 0 to 22), in `crates/prolly/src/rule_table.rs` | `crates/prolly/src/rule_table.rs:10` | pub(crate) const EXP_INT: [u64; 23] = [ |
| 368 | docs/design/store-format.md | The table F has 1025 values (j = 0 to 1024) | `crates/prolly/src/rule_table.rs:17` | pub(crate) const EXP_FRAC: [u64; 1025] = [ |
| 369 | docs/design/store-format.md | `scripts/prolly-table/gen_table.py` makes the tables; its check mode compares the file | `scripts/prolly-table/gen_table.py:55` | if len(argv) == 3 and argv[1] == "--check": |
| 370 | docs/design/store-format.md | The script uses 60 decimal digits | `scripts/prolly-table/gen_table.py:18` | getcontext().prec = 60 |
| 371 | docs/design/store-format.md | The BLAKE3 hash of the tables, pinned by golden_root | `crates/prolly/src/tests.rs:88` | "6a72017ef6d3d7daf2ea9385afe01ac20fd4bf85610a5179c9bc7384bcc369e4" |
| 372 | docs/design/store-format.md | The test golden_root | `crates/prolly/src/tests.rs:75` | fn golden_root() { |
| 373 | docs/design/store-format.md | The test fixed_point_matches_float checks the error | `crates/prolly/src/tests.rs:143` | fn fixed_point_matches_float() { |
| 374 | docs/design/store-format.md | The boundary hash: BLAKE3 over the byte level + 1 and the key, first 4 bytes LE | `crates/prolly/src/rule.rs:20` | h.update(&[level.wrapping_add(1)]); |
| 375 | docs/design/store-format.md | With a salt BLAKE3 runs in keyed mode | `crates/prolly/src/rule.rs:30` | let mut h = blake3::Hasher::new_keyed(salt); |
| 376 | docs/design/store-format.md | WEIBULL_L is 8192 | `crates/prolly/src/lib.rs:178` | pub const WEIBULL_L: u64 = 8_192; |
| 377 | docs/design/store-format.md | WEIBULL_K is 4; the code writes s * s * s * s | `crates/prolly/src/lib.rs:180` | pub const WEIBULL_K: u32 = 4; |
| 378 | docs/design/store-format.md | The fourth power in the code | `crates/prolly/src/rule.rs:75` | s * s * s * s |
| 379 | docs/design/store-format.md | NODE_MAX is 16384 | `crates/prolly/src/lib.rs:172` | pub const NODE_MAX: usize = 16_384; |
| 380 | docs/design/store-format.md | NODE_MIN is 512 | `crates/prolly/src/lib.rs:170` | pub const NODE_MIN: usize = 512; |
| 381 | docs/design/store-format.md | MAX_ENTRY is 2048 | `crates/prolly/src/lib.rs:174` | pub const MAX_ENTRY: usize = 2_048; |
| 382 | docs/design/store-format.md | MAX_KEY is 1024 | `crates/prolly/src/lib.rs:176` | pub const MAX_KEY: usize = 1_024; |
| 383 | docs/design/store-format.md | NODE_HEADER is 10 | `crates/prolly/src/lib.rs:168` | pub const NODE_HEADER: usize = 10; |
| 384 | docs/design/store-format.md | MAX_NODE_MAX is 32768 | `crates/prolly/src/lib.rs:186` | pub const MAX_NODE_MAX: usize = 32_768; |
| 385 | docs/design/store-format.md | RULE_VERSION is 1 | `crates/prolly/src/lib.rs:166` | pub const RULE_VERSION: u8 = 1; |
| 386 | docs/design/store-format.md | The config 8192/16384 has 23,479,915 nodes at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:65` | nodes_1b layout=a l=8192 node_max=16384 nodes=23479915 |
| 387 | docs/design/store-format.md | The config 8192/32768 has 23,479,815 nodes at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:74` | nodes_1b layout=a l=8192 node_max=32768 nodes=23479815 |
| 388 | docs/design/store-format.md | The base config has 0.00000 forced cuts | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:75` | rule config l=4096 node_max=16384 forced_share=0.00000 max=0.00500 pass |
| 389 | docs/design/store-format.md | 8192/16384: forced 0.00011 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:76` | rule config l=8192 node_max=16384 forced_share=0.00011 max=0.00500 pass |
| 390 | docs/design/store-format.md | 8192/16384: nodes ratio 0.4965 (at most 0.65) | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:77` | rule config l=8192 node_max=16384 n1b_ratio measured=0.4965 max=0.65 pass |
| 391 | docs/design/store-format.md | 8192/16384: bytes ratio 1.683 (at most 2.5) | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:78` | rule config l=8192 node_max=16384 bytes_ratio measured=1.683 max=2.5 pass |
| 392 | docs/design/store-format.md | 8192/16384: CPU ratio 1.639 (at most 2) | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:79` | rule config l=8192 node_max=16384 cpu_ratio measured=1.639 max=2 pass |
| 393 | docs/design/store-format.md | 8192/32768: forced 0.00000 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:80` | rule config l=8192 node_max=32768 forced_share=0.00000 max=0.00500 pass |
| 394 | docs/design/store-format.md | 8192/32768: nodes ratio 0.4965 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:81` | rule config l=8192 node_max=32768 n1b_ratio measured=0.4965 max=0.65 pass |
| 395 | docs/design/store-format.md | 8192/32768: bytes ratio 1.683 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:82` | rule config l=8192 node_max=32768 bytes_ratio measured=1.683 max=2.5 pass |
| 396 | docs/design/store-format.md | 8192/32768: CPU ratio 1.610 | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:83` | rule config l=8192 node_max=32768 cpu_ratio measured=1.61 max=2 pass |
| 397 | docs/design/store-format.md | The salt is the key of keyed BLAKE3; the default is no salt | `crates/slicefs/src/content.rs:99` | /// `--boundary-salt` of `seed`: the per-store key of the boundary hash of |
| 398 | docs/design/store-format.md | A reader needs no salt (boundary-salt is ro_compat) | `crates/slicefs/src/header.rs:72` | /// metadata trees (reading does not use the salt), but must not write them, |
| 399 | docs/design/store-format.md | slicefs rehash keeps the salt of the source in the copy | `crates/slicefs/src/rehash.rs:23` | //! The new store keeps the node ID and the boundary salt of the source: the |
| 400 | docs/design/store-format.md | Scale: inode_data at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:60` | map=inode entries_1b=1000000000 depth=5 levels=6048100/40600/273/2/1 nodes=6088976 |
| 401 | docs/design/store-format.md | Scale: dir_data at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:61` | map=dir entries_1b=100036700 depth=4 levels=604900/4400/33/1 nodes=609334 |
| 402 | docs/design/store-format.md | Scale: manifest_data at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:62` | map=manifest entries_1b=899963300 depth=5 levels=5448000/37600/260/2/1 nodes=5485863 |
| 403 | docs/design/store-format.md | Scale: xattr_data at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:63` | map=xattr entries_1b=49818700 depth=4 levels=302300/2100/15/1 nodes=304416 |
| 404 | docs/design/store-format.md | Scale: refcounts at 1B | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:64` | map=refcounts entries_1b=1799926600 depth=5 levels=10880200/110000/1113/12/1 nodes=10991326 |
| 405 | docs/design/store-format.md | One change at 10,000,000 files touches 52 nodes | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:57` | n=10000000 layout=a l=8192 node_max=16384 pattern=one k=1 commits=10 nodes=52 |
| 406 | docs/design/store-format.md | At the base config one change touches 63 nodes | `.planning/milestones/v2.3-phases/25-prolly-format-and-layout/runs/layout/decision.txt:5` | n=10000000 layout=a l=4096 node_max=16384 pattern=one k=1 commits=10 nodes=63 |
| 407 | docs/design/store-format.md | The maps go through `crates/metadata/src/pmap.rs` with an overlay in RAM | `crates/metadata/src/pmap.rs:1` | //! A metadata map as a prolly tree (`prolly`) with an overlay of the |
| 408 | docs/design/store-format.md | The node cache cap is `--meta-cache-size`, default 64 MiB | `crates/metadata/src/store_io.rs:211` | pub const NODE_CACHE_BYTES: usize = 64 << 20; |
| 409 | docs/design/store-format.md | `--meta-cache-size` is the byte cap of the node cache | `crates/slicefs/src/mount.rs:608` | /// `--meta-cache-size`: the byte cap of the metadata node cache (`None`: |
| 410 | docs/design/store-format.md | A key is an ObjectKey of 33 bytes (KEY_BYTES): hash tag then 32-byte digest | `crates/slicefs-traits/src/key.rs:17` | pub struct ObjectKey(pub [u8; KEY_BYTES]); |
| 411 | docs/design/store-format.md | A branch is an engine branch, a tag an engine tag; pin/<uuid> and tmp/<uuid> | `crates/metadata/src/names.rs:4` | //! A pin is an engine tag named `pin/<uuid>`, and a temporary branch is an |
| 412 | docs/design/store-format.md | sys/ is for the store itself | `crates/metadata/src/names.rs:6` | //! are reserved ([`check_user_name`]); `sys/` is for the store itself (the |
| 413 | docs/design/store-format.md | The properties of a ref are in the note of its engine commit | `crates/metadata/src/names.rs:11` | //! The properties of a ref are written once, when the ref is made, in the |
| 414 | docs/design/store-format.md | The root of each engine commit of a branch, tag or pin is one commit object | `crates/metadata/src/names.rs:19` | //! The root of each engine commit of a branch, tag or pin is one |
| 415 | docs/design/store-format.md | The code is `crates/metadata/src/commit.rs` (`Commit::encode`) | `crates/metadata/src/commit.rs:97` | pub fn encode(&self) -> Vec<u8> { |
| 416 | docs/design/store-format.md | `Commit::decode` parses the bytes | `crates/metadata/src/commit.rs:121` | pub fn decode(bytes: &[u8]) -> Result<Commit, CommitError> { |
| 417 | docs/design/store-format.md | COMMIT_PREFIX is slicefs-commit-v1 and a zero byte (18 bytes) | `crates/metadata/src/commit.rs:32` | pub const COMMIT_PREFIX: &[u8; 18] = b"slicefs-commit-v1\0"; |
| 418 | docs/design/store-format.md | COMMIT_VERSION is 1 | `crates/metadata/src/commit.rs:35` | pub const COMMIT_VERSION: u8 = 1; |
| 419 | docs/design/store-format.md | The parent count is one byte, at most 255 | `crates/metadata/src/commit.rs:105` | out.push(self.parents.len() as u8); |
| 420 | docs/design/store-format.md | The time is u64 Unix seconds, then the 16-byte node, then the u32 message length | `crates/metadata/src/commit.rs:111` | out.extend_from_slice(&(msg.len() as u32).to_le_bytes()); |
| 421 | docs/design/store-format.md | A commit with no parent and no message has 81 bytes | `crates/metadata/src/commit.rs:41` | const FIXED: usize = COMMIT_PREFIX.len() + 1 + KEY_BYTES + 1 + 8 + 16 + 4; |
| 422 | docs/design/store-format.md | MAX_MESSAGE is 64 KiB | `crates/metadata/src/commit.rs:38` | pub const MAX_MESSAGE: usize = 64 * 1024; |
| 423 | docs/design/store-format.md | MAX_COMMIT_BYTES: 255 parents and the largest message | `crates/metadata/src/commit.rs:45` | pub const MAX_COMMIT_BYTES: usize = FIXED + u8::MAX as usize * KEY_BYTES + MAX_MESSAGE; |
| 424 | docs/design/store-format.md | An empty message is written as length 0 | `crates/metadata/src/commit.rs:94` | /// The canonical bytes of this commit. An empty message is written as |
| 425 | docs/design/store-format.md | The decoder refuses a wrong prefix | `crates/metadata/src/commit.rs:124` | return Err(CommitError::Bad("wrong prefix".into())); |
| 426 | docs/design/store-format.md | The decoder refuses a message that is not UTF-8 | `crates/metadata/src/commit.rs:145` | CommitError::Bad("message is not UTF-8".into()) |
| 427 | docs/design/store-format.md | The decoder refuses trailing bytes | `crates/metadata/src/commit.rs:149` | return Err(CommitError::Bad("trailing bytes".into())); |
| 428 | docs/design/store-format.md | The decoder checks each length before a read | `crates/metadata/src/commit.rs:168` | return Err(CommitError::Bad("cut short".into())); |
| 429 | docs/design/store-format.md | write_commit stores one object of kind K_COMMIT | `crates/metadata/src/commit.rs:180` | w.put_kind(crate::kinds::K_COMMIT, &c.encode()) |
| 430 | docs/design/store-format.md | The engine links the tree and not the parents | `crates/metadata/src/commit.rs:177` | /// links the tree of the commit (a root record that is in the store) and not |
| 431 | docs/design/store-format.md | Parents are weak links that GC never follows | `crates/metadata/src/commit.rs:47` | /// A commit. `tree` is a strong link (GC keeps it); `parents` are weak |
| 432 | docs/design/store-format.md | read_commit reads the object whole and refuses one over MAX_COMMIT_BYTES | `crates/metadata/src/commit.rs:190` | if bytes.len() > MAX_COMMIT_BYTES { |
| 433 | docs/design/store-format.md | The prefix keeps commit bytes apart from other kinds | `crates/metadata/src/commit.rs:23` | //! The prefix separates commit bytes from every other object kind: a node |
| 434 | docs/design/store-format.md | The note of a ref has its own version (NOTE_VERSION) | `crates/metadata/src/names.rs:250` | pub const NOTE_VERSION: u8 = 1; |
| 435 | docs/design/store-format.md | A store of another format number is refused | `crates/slicefs/src/header.rs:653` | /// number is parsed (the free text is not compared). A number below or |
| 436 | docs/design/store-format.md | Every format 10 header has the incompat flag engine | `crates/slicefs/src/header.rs:87` | /// files of older formats. Every format 10 header has it; an older build must |

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/store-format.md | rewritten | yes | ok |
| docs/design/limits.md | paragraph | yes | ok |
| docs/design/metadata-maps.md | paragraph | yes | ok |

The draft of the page was kept in the scratch folder before the af:plain
pass. `same-facts DRAFT docs/design/store-format.md` gave `same-facts: ok`.
The pass removed the -ing forms and the perfect tenses, and rewrapped long
lines. The lines in `limits.md` and `metadata-maps.md` only change the
heading name, so the text was already plain.

## Cut sections

- "Registry entry", "Registry checkpoint", "RootUpdate record": the code has
  no root registry and no RootUpdate record now. Refs are engine names.
- "Ref files in the store" (the `roots/` part, `mount.lock`, the ref record
  bytes): refs are engine branches and tags with a note; `refs.md` gives them.
- "This build and the prolly maps" (the text about flat maps beside the
  trees): replaced by "The maps in this build", as built.
- The old pack index and segment formats: the engine owns packs; there is no
  segment file.
- The power-loss paragraph: it described the old `FORMAT` file and the
  in-place rehash of format 9.
- The comparison with another file system in the scale section: no fact of
  this build depends on it.
- The heading suffixes "(phase 41)" and "(store format 9)": the store is
  format 10.

## Checks

At HEAD of the branch (before the SUMMARY commit):

```
$ python3 -I scripts/docs-check.py facts .planning/phases/43-cleanup-docs-and-close-out/43-08-SUMMARY.md docs/design/store-format.md
docs/design/store-format.md: 436 fact rows
facts: ok                                     (exit 0)
$ python3 -I scripts/docs-check.py pages docs/design/store-format.md
pages: ok                                     (exit 0)
$ python3 -I scripts/docs-check.py inbound docs/design/store-format.md
inbound: ok                                   (exit 0)
$ python3 -I scripts/docs-check.py same-facts DRAFT docs/design/store-format.md
same-facts: ok                                (exit 0)
$ python3 -I scripts/docs-check.py stale docs/design/store-format.md
docs/design/store-format.md: 974 lines of text stale or later terms: 0
```

Acceptance greps: stale terms before "Metadata maps" 0; `K_FORMAT` 1;
`slicefs-store 10` 6; the removed headings 0; `SFMF`/`SFRN` 0;
"Metadata maps (store format 9)" in `limits.md` and `metadata-maps.md` 0.
No `.rs` file changed.

`pages` of `limits.md` and `metadata-maps.md` still fails on their other
lines (registry, checkpoint). The plan says these lines are out of scope
(plan 43-09 lists them); `inbound` is the gate, and it passes.

## Deviations from Plan

1. **Rebase.** `develop` moved to `5987cc35` (43-07 merged) during the work.
   The branch was rebased onto it. The commit count is measured from
   `5987cc35`; the execution base of the fact rows stays `642ea89a` (the
   cited code did not change between the two).
2. **Header samples.** No command prints the header text: it is a
   zstd-compressed object in a pack. A scratch tool (outside the repository)
   read the object of real stores made by `slicefs seed`. The node ID and the
   salt in the samples are sample values.
3. **Cut text.** The power-loss paragraph is cut: `scripts/power-loss/README.md`
   still describes the old `FORMAT` file and in-place rehash. That README is
   not part of this plan; plan 43-09 can list it.
4. **Measurement history.** The decision tables keep the numbers of the runs,
   but say "one real source (two versions of a public source tree)" in place
   of the old name of the test input. The old page gave the origin of
   `NODE_MIN` by an outside name; the page now says that all three configs
   use the same `NODE_MIN` (commit `54ec115d`).
5. **Messages.** M8, M13, M14, M15 and M17 are gone from `header.rs`. M12 and
   M21 to M30 are new. M20 is now "the store exists". `seed --hash` on a
   store that exists gets M20, not M22.
6. **Task commits.** Task 3 has one commit for the af:plain pass, one for
   this SUMMARY, one page fix after a review (`54ec115d`), and one SUMMARY
   update. `commits: 5` counts `5987cc35..54ec115d`.
7. **Workflow steps the user rules override.** No merge, no CI re-run, no
   write to STATE.md, ROADMAP.md or REQUIREMENTS.md. The branch name is
   `docs/43-08-store-format` (the user rule), not an `agent-*` name.
8. **Long lines.** Line 505 of the page is one code span (a message text); it
   stays one line.
9. **af:plain method.** The plan asks for one af:plain call per section of
   about 150 lines. The pass was one skill call, then a script scan of the
   whole page for -ing forms and perfect tenses, and a read and edit of each
   section (four parts of about 180 to 400 lines).

## Known Stubs

None.

## Self-Check: PASSED

- Files: `docs/design/store-format.md`, `docs/design/limits.md`, `docs/design/metadata-maps.md` and this SUMMARY exist.
- Commits on the branch: `3d3b64a7`, `4c8b1b69`, `8c19cbf4`, `972e73d5`, `54ec115d` (and the commit of this update).
