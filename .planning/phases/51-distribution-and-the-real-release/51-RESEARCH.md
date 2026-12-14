# Phase 51: Distribution and the real release - Research

**Researched:** 2026-12-13
**Domain:** GitHub Actions release pipeline extension: Homebrew formula in the repo, `.deb`/`.rpm` from release archives, GHCR image, tag ruleset bypass, release-day sequence
**Confidence:** MEDIUM (repo facts HIGH; Homebrew, GHCR and ruleset-bypass behavior MEDIUM/LOW: see the Assumptions Log, three items can only be settled by a probe or by the first real run)

<user_constraints>

> **Note (2026-12-13, after the plan step):** the plan numbers in this file are the first 9-plan proposal. The final plans are 51-01 to 51-11: research 51-06 is now 51-06 and 51-07, and research 51-07 to 51-09 are now 51-08 to 51-11. The version bump is done (PR #593, merged), so Pitfall 8 and Q-1 are closed.

## User Constraints (from CONTEXT.md)

### Locked Decisions

- **D-01 (OWNER, 2026-12-13):** The release version is **v2.6.0**. The owner said that a separate PR bumps every workspace crate to 2.6.0. At plan time (2026-12-13, `origin/develop` c9d90221) every crate is still `0.1.0` and no bump PR was found (open, closed or merged). So the plans make `bash scripts/release/check-version.sh tag v2.6.0` on `develop` a precondition gate of the release plan. The plans do not do the bump themselves (see Open questions Q-1).
- **D-02 (OWNER, 2026-12-13, one-way-ish admin action):** Tag ruleset 29175082 ("No v* release tags until the v2.6 close", target tag, `refs/tags/v*`, rules creation/update/deletion, enforcement active, no bypass actors today) **stays on**. Add a bypass for the **GitHub Actions app only**, so that only `release.yml` on `main` can make a `v*` tag. The change is a plan step with a **human checkpoint**: the plan shows the exact `gh api` call (method, path, full body) and the read-back first; the owner (or the orchestrator with the owner's explicit OK in that session) runs it. No executor runs it on its own.
- **D-03 (OWNER, 2026-12-13):** The Homebrew formula is **in the slicefs repository** (no separate `homebrew-slicefs` repository). A user taps it with the full repository URL (`brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs`). REL-06 in REQUIREMENTS.md is changed to say this (done in the plan PR).
- **D-04 (OWNER, earlier):** glibc is the recommended Linux build. musl is only a fallback (about 6x slower reads). No mimalloc or other allocator for musl. This closes the open musl allocator checkpoint of 50-02.
- **D-05 (OWNER, earlier):** macOS signing and notarization (#191) is deferred to 2027-11-18. The macOS binary ships unsigned. The release notes give the `xattr -d com.apple.quarantine` command (and the Homebrew formula notes it too when it applies).
- **D-06 (OWNER, real release rule):** Tag and publish from `main` through `release.yml` (mode `release`) ONLY at the very end of the phase, and ONLY after the owner confirms again in that session. The last plan has a `checkpoint:human-verify` (or `checkpoint:decision`) before the release-mode run. `main` gets `develop` by a PR `develop` -> `main`; the owner merges it. `crash.yml` must pass on `develop` before the release (it passed on 2026-12-13, run 49122767757; `scripts/release/crash-gate.sh` checks that the newest run on `develop` passed and that its head is in the release SHA, so the plan checks this again at release time and does not hardcode the run id).
- **D-07 (OWNER, scope):** From REL-06/REL-07: Homebrew (#192), `.deb` and `.rpm` (#193), Docker image (#194); close #178 (move #191 out of it; #191 stays open until 2027-11-18); close #179 to #195 except #191 when their evidence is on the real release; close Product-readiness #162 and #163 as duplicates.
- **D-08 (OWNER rules, every plan states them for its executor in full):**
  - Work only in your own git worktree from `origin/develop` (fetch first). PRs go into `develop` (`gh pr create --base develop`).
  - A PR merges only when `gh pr checks <N>` exits 0 AND the PR head contains the current `develop`. Executors never merge, never re-run CI, never tag, never create a release or a draft, never touch `main`.
  - Every commit message ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. PR bodies end with `🤖 Generated with [Claude Code](https://claude.com/claude-code)`.
  - Docs, PR bodies and issue text in plain ASD-STE100 English through the `af:plain` skill.
  - Public text: no license talk, no home paths, no email; never name the owner's work projects or the first user of SliceFS (say "a program that embeds SliceFS").
  - FUSE only in Docker (OrbStack locally). Cure causes; never raise a timeout or add a retry to make a test pass. Every wait loop is bounded. No `pkill`, `pgrep`, `killall`, no bare `git stash`. No `cargo fmt`.
  - A flake seen once gets an issue (label bug) the same day.

### Decided autonomously (reversible; report to the owner)

- **D-09 (reversible): Docker image uses the glibc binary.** #194 says "the static musl binary". D-04 makes glibc the recommended build and musl about 6x slower on reads, so the image is a small Debian slim base with `fuse3` (for `fusermount3`) and the glibc release binary, for `linux/amd64` and `linux/arm64`, pushed to GHCR (`ghcr.io/o2alexanderfedin/slicefs`). The docs give `--device /dev/fuse --cap-add SYS_ADMIN`. Reversible: the base and binary can change in a later release.
- **D-10 (reversible): `.deb` and `.rpm` packages hold the glibc binary** (x86_64 and aarch64), depend on `fuse3`, and ship the man pages and shell completions that the Phase 50 archives already have. Tools: research picks (`cargo-deb` / `cargo-generate-rpm` per #193, or `nfpm`, from the release archives).
- **D-11 (reversible): every new file goes through the Phase 50 pipeline**: it is in `manifest.sh`, in `SHA256SUMS`, built and checked in a dry run, uploaded by the draft stage, and tested before the draft (deb in a clean Debian/Ubuntu container, rpm in a clean Fedora container, `slicefs --version` in the Docker image). A dry run pushes no image to GHCR (or pushes only an untagged/test tag; research decides) and writes no release object.
- **D-12 (gate): a green full dry run of `release.yml` on `develop`** with all Phase 51 channels is a precondition of the release plan. Phase 50 is not marked complete in ROADMAP and has no VERIFICATION file; `deferred-items.md` (50-01) names a clippy failure that stopped full dry runs. The code now has `#[allow(clippy::type_complexity, reason = ...)]` at `crates/storage-engine/src/collect.rs`; the plan checks with a real dry run, not by reading.
- **D-13: storage-s3 on main.** The `develop` -> `main` merge starts the first `storage-s3.yml` run on `main` (S3-02 of v2.5). The plan adds that run id to `42-VERIFICATION.md`.

### Claude's Discretion

- Script names under `scripts/release/`, job names in `release.yml`, file layout (`Formula/slicefs.rb`, `packaging/`, `docker/` or similar), caching.

### Deferred Ideas (OUT OF SCOPE)

- macOS signing and notarization (#191): 2027-11-18.
- crates.io publishing: not possible while the build uses the patched `vendor/fuser` path dependency.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| REL-06 | Distribution: a Homebrew tap (#192), `.deb` and `.rpm` packages (#193), a Docker image (#194). Formula in the slicefs repo; tapped with the full URL. macOS binary unsigned; notes give the `xattr -d com.apple.quarantine` command. | R-3 (formula, Requirement for FUSE-T, tap trust, sha256 path), nfpm packages section, GHCR/Docker section, notes "Install" section, Validation Architecture rows V-1..V-8 |
| REL-07 | A real release tagged and published from `main` through `release.yml`; #178 closed (#191 stays), #162 and #163 closed as duplicates. | R-1 (ruleset bypass and probe), R-2 (no workflow triggers from `GITHUB_TOKEN`), release-day sequence, issue-closing list, rows V-9..V-14 |
</phase_requirements>

## Summary

Phase 50 is merged and works: the last full dry run (run 48741227686, branch `feature/50-05-publish`, 2026-12-11) ended `success` with every job green, including `safety / clippy-linux` and `safety / clippy-macos`, so the clippy item of `deferred-items.md` is fixed. But `release.yml` has never run on `develop` or `main` since Phase 50, and no 2.6.0 bump PR exists (all 11 workspace crates still say `0.1.0`). Phase 51 adds three channels on top of one existing set of glibc and macOS archives, with no second compile: a Homebrew formula generated from the published `SHA256SUMS`, four `.deb`/`.rpm` files made by `nfpm` from the two glibc archives, and a two-architecture Debian image. The packages join `manifest.sh` and `SHA256SUMS` (so they are attested for free). The formula and the image do not become release files.

Three owner-level facts change the plan. (1) "Only `release.yml` on `main` can make a `v*` tag" cannot be guaranteed by a bypass for the GitHub Actions app: the bypass is per app, not per workflow or ref, so any workflow job with `contents: write` on any branch can create, move and delete `v*` tags, and the repository has a collaborator with push access. Whether the API even accepts app 15368 on a user-owned repo, and whether a `GITHUB_TOKEN` push counts as that app, is not settled by any official page: the plan must run a probe at the checkpoint (a negative control before the PUT, a positive test after) and the owner must decide a fallback in advance (Q-2). (2) A formula cannot depend on a cask, by Homebrew design; the macOS binary loads `@rpath/libfuse-t.dylib` even for `--version`, so the formula needs a fatal `Requirement` (or caveats) and every test must install the FUSE-T cask first. Homebrew 6.0.0 added tap trust, so the documented install is the fully qualified `brew install o2alexanderfedin/slicefs/slicefs`. (3) The sha256 values exist only after the release, so a correct `Formula/slicefs.rb` can reach `main` only through a second `develop` -> `main` PR after the release; the notes of the real release are written before that and must say so honestly.

The image push needs `packages: write`. `check-workflow.py` forbids that permission everywhere today (rule R2, and a self-test case that uses exactly that), so the push must be a new, separately gated write job in `release.yml` after `publish`, and the checker, its `good` fixture and its `jobs=8 write=...` expectation change. Everything else (formula test, package build and test, image build and test) fits in a new reusable `release-dist.yml` with no write permission, which the checker already covers (R1, R2, R7, R8).

**Primary recommendation:** Wave 1 builds the channel scripts in disjoint files (formula generator, nfpm packaging, image scripts, #462 fix) and runs the ruleset checkpoint with a probe; one wiring plan then owns every shared file (`release.yml`, new `release-dist.yml`, `manifest.sh`, `assemble.sh`, `check-workflow.py` + fixtures, `make-notes.sh`, `publish.sh`); docs follow; a gate plan proves a green full dry run on `develop`; the last plan is the owner-confirmed release with a second `develop` -> `main` PR for the formula.

## Answers to the research questions

### R-1: ruleset bypass (D-02)

**Current ruleset** [VERIFIED: `gh api repos/o2alexanderfedin/slicefs/rulesets/29175082`, 2026-12-13]: `"name":"No v* release tags until the v2.6 close","target":"tag","enforcement":"active","conditions":{"ref_name":{"exclude":[],"include":["refs/tags/v*"]}},"rules":[{"type":"creation"},{"type":"update"},{"type":"deletion"}],"bypass_actors":[],"current_user_can_bypass":"never"`. It is the only ruleset (`gh api repos/.../rulesets` lists one). The repository is public and user-owned [VERIFIED: `gh api repos/o2alexanderfedin/slicefs --jq '{private,owner:.owner.type}'` gave `"owner":"User","private":false`].

**The actor.** `{"actor_id": 15368, "actor_type": "Integration", "bypass_mode": "always"}`. The id is the GitHub Actions app [VERIFIED: `gh api apps/github-actions` gave `{"id":15368,"name":"GitHub Actions","slug":"github-actions"}`]. The schema (`actor_type` in Integration, OrganizationAdmin, RepositoryRole, Team, DeployKey, User; `bypass_mode` in always, pull_request, exempt; `actor_id` required for Integration) is [CITED: docs.github.com/en/rest/repos/rules]. Use `always`: `pull_request` limits a bypass to changes made through a pull request, which a tag never is [ASSUMED from the mode name; the page lists the modes without defining it]. Do not use `exempt`: it writes no audit entry [CITED: same page], and a bypass audit entry is wanted for a one-time release.

**Full PUT body** (every current field kept; the docs do not say whether omitted fields are kept on PUT [CITED: same page], so send them all):

```json
{
  "name": "No v* release tags until the v2.6 close",
  "target": "tag",
  "enforcement": "active",
  "conditions": { "ref_name": { "include": ["refs/tags/v*"], "exclude": [] } },
  "rules": [ { "type": "creation" }, { "type": "update" }, { "type": "deletion" } ],
  "bypass_actors": [ { "actor_id": 15368, "actor_type": "Integration", "bypass_mode": "always" } ]
}
```

Call: `gh api -X PUT repos/o2alexanderfedin/slicefs/rulesets/29175082 --input <body.json>`. Read-back: `gh api repos/o2alexanderfedin/slicefs/rulesets/29175082 | jq 'del(.updated_at,.created_at)'` must equal the current JSON plus the one `bypass_actors` entry. Rollback: the same body with `"bypass_actors": []`.

**Is it accepted, and does a `GITHUB_TOKEN` tag push count as that app? Not settled.** [ASSUMED] both. Evidence, all non-authoritative and conflicting:
- A third-party repository issue proposes exactly this entry (15368, Integration) and says "Must verify before relying on it" and "Settle it with one test" [CITED: github.com/serapeum-org/pyramids-lazy/issues/51]. It reports no result.
- Another report says the GitHub Actions app does not appear in the UI bypass dropdown and that a PAT was used instead [CITED: github.com/hossain-khan/social-sync/issues/31]. The API may still take the id; no source shows it.
- One repository documents that adding app 15368 "would cover the GITHUB_TOKEN of any workflow on any branch" and used a `DeployKey` bypass instead; its read-back was `[{"actor_id":null,"actor_type":"DeployKey","bypass_mode":"always"}]` [CITED: github.com/pedrorezendefig/hospital-reunioes/issues/1011]. That is third-party evidence that the `DeployKey` actor type works in the API.
- A repository with a tag ruleset (creation, deletion, non-fast-forward) and no Actions entry shows a successful release tag push by the Actions bot [CITED: github.com/shakenfist/development/issues/215]. This does not prove that the ruleset lets the token through (the report does not say which token or ruleset state applied), so it is not a basis for skipping the bypass.

**Probe (put it in the checkpoint plan; owner or orchestrator runs it with the owner's explicit OK).** A throwaway branch (for example `probe/tag-bypass`, not `ci/**`, which `macos-mounts.yml` watches [VERIFIED: its header comment "or on a ci/** branch"]) holds one workflow with `on: push: branches: [probe/tag-bypass]`, `permissions: contents: write`, and one step that tags `v0.0.0-probe-$GITHUB_RUN_ID` at `GITHUB_SHA`, pushes it, then deletes it. Run order: (1) before the PUT: the push must be refused (negative control: shows the probe can fail); (2) PUT, read-back; (3) probe again: the push and the delete must both succeed; (4) delete the branch. A tag push by `GITHUB_TOKEN` creates no workflow run [CITED, see R-2], so no stray run starts. If step 3 fails, nothing else has been written: no draft, no tag.

**Fallbacks to decide in advance (Q-2):** (a) `DeployKey` bypass (`{"actor_id": null, "actor_type": "DeployKey", "bypass_mode": "always"}`) with a deploy key that has write access, stored as an environment secret of an environment `release` limited to branch `main`; the `tag` stage then pushes over SSH. This is the only option that makes "only `release.yml` on `main`" true [ASSUMED: environment branch restriction available for a public user-owned repo; `gh api repos/o2alexanderfedin/slicefs/environments` shows 0 environments today]. It changes `publish.sh tag` and the `tag` job. (b) a GitHub App owned by the owner (create-github-app-token): more setup, same effect as (a). (c) no bypass: the owner lifts the ruleset by hand for the release; this contradicts D-02.

**Which workflows can write today** [VERIFIED: grep of `.github/workflows/*.yml` for `write` and `permissions`; default token permission `gh api repos/o2alexanderfedin/slicefs/actions/permissions/workflow` gave `{"default_workflow_permissions":"read","can_approve_pull_request_reviews":false}`]:
- `release.yml`: jobs `draft`, `tag`, `publish` have `contents: write` (`contents: write` at lines 294, 322 and 350); job `attest` has `id-token: write` and `attestations: write`.
- `ci.yml` and `macos-mounts.yml` declare no `permissions:` key, so they get the repo default `read`. All other workflow files declare top-level `permissions: contents: read`.

So today exactly one file can write. **The claim "only `release.yml` on `main` can make a `v*` tag" does not hold once the app is a bypass actor.** The bypass applies to any run whose token has `contents: write`, on any ref, for creation, update and deletion of `v*` tags. A person with push access can push a branch that holds a workflow with `permissions: contents: write` and a tag step; no pull request is needed (a branch push runs the branch copy). The repository has a collaborator with push access and without admin [VERIFIED: `gh api repos/o2alexanderfedin/slicefs/collaborators` gave one entry with `push=true admin=false maintain=false`]. The guards that exist (`plan.sh` stops mode release off `refs/heads/main`; the guard of `publish.sh` lines 259-262 checks `GITHUB_ACTIONS`, `GITHUB_EVENT_NAME`, `GITHUB_REF`, `MODE`) are code inside the run and bind only the release scripts, not a rogue workflow. This is Q-2. Cheap partial mitigation for option "accept": a new check rule R11 in the CI job `release-scripts` that fails when any workflow file other than `release.yml` contains `contents: write`, `write-all` or `permissions: write`. Use a plain text scan for R11, not the constrained YAML parser (other workflow files may use YAML the parser refuses with exit 2). A branch push still skips CI, so R11 is a tripwire, not a lock.

### R-2: do `GITHUB_TOKEN` tags and releases start workflows?

No, except `workflow_dispatch` and `repository_dispatch`: "events triggered by the `GITHUB_TOKEN` will not create a new workflow run, with the following exceptions: `workflow_dispatch` and `repository_dispatch`" [CITED: docs.github.com/en/actions/using-workflows/triggering-a-workflow]. So a tag push and a release publish made by the `tag` and `publish` jobs start nothing. The deb, rpm and image steps must be jobs inside `release.yml` (or reusable workflows it calls), never separate workflows on `push: tags` or `release: published`. The same rule means the `develop` -> `main` merge (a user action) does start `storage-s3.yml` and `ci.yml` on `main`, and a formula PR merge by the owner starts workflows normally.

### R-3: Homebrew formula in the repo

- **Layout.** A `Formula/` directory is searched first; "the first available directory is used" among `Formula`, `HomebrewFormula` and the repo root [CITED: docs.brew.sh/How-to-Create-and-Maintain-a-Tap]. Put `Formula/slicefs.rb` at the repo root. The `homebrew-` repo-name prefix is only a recommendation; the two-argument `brew tap user/repo URL` "clones a repository from the specified Git URL" with no naming rule [CITED: docs.brew.sh/Taps]. The tap lands in the local tap directory `o2alexanderfedin/homebrew-slicefs` [ASSUMED: Homebrew's tap-directory naming]. The repository is about 44 MB [VERIFIED: `gh api repos/o2alexanderfedin/slicefs --jq .size` gave 44499 KB], so the clone is small.
- **Tap trust (new).** "Non-official taps require explicit trust by default since Homebrew 6.0.0" (release dated 2026/06/11); `brew install user/repository/formula` "trusts only that formula" [CITED: docs.brew.sh/Tap-Trust, docs.brew.sh/Taps]. Hosted macOS and Ubuntu runners have Homebrew 7.0.17 [CITED: runner-images Ubuntu2404-Readme and macos-15-arm64-Readme]. So the documented user command is `brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs` then `brew install o2alexanderfedin/slicefs/slicefs`. Every CI call uses the fully qualified name. Do not use `HOMEBREW_NO_REQUIRE_TAP_TRUST` (deprecated).
- **FUSE-T dependency.** "formulae cannot depend on casks, by design" (maintainer, issue closed as not planned) [CITED: github.com/Homebrew/brew/issues/17326]. The closest tool is a `Requirement`. A third-party quote shows the pattern: `class MacFuseRequirement < Requirement`, `fatal true`, a `satisfy` block that tests for a file, and a `message` that says "Please run `brew install --cask macfuse` first." [CITED: github.com/gerard/ext4fuse/issues/66, a quoted formula]. For SliceFS: satisfy = the file `/usr/local/lib/libfuse-t.dylib` exists (the FUSE-T installer puts the library there [VERIFIED: `scripts/release/macos-check.sh:8-9`: "has exactly one LC_RPATH, with the path /usr/local/lib (where the FUSE-T"]); message = `brew install --cask macos-fuse-t/cask/fuse-t` (the command already used at `.github/workflows/release-macos.yml:163`). The Requirement API details in Homebrew 7 are [ASSUMED]; the CI test proves them (run the install once without FUSE-T and expect the message, then install the cask and expect success). If the Requirement DSL fails in Homebrew 7, fall back to `caveats` and keep the tests that install the cask first.
- **Why the cask must be present for tests.** `release-macos.yml:161`: "dyld must find @rpath/libfuse-t.dylib even for --version." So `brew install` of the formula then `slicefs --version` needs FUSE-T installed on the runner first. `slicefs --version` prints `slicefs <V without v>` [VERIFIED: `scripts/release/check-binary.sh:4`: `BIN --version prints "slicefs <V without v>"`].
- **Per-platform formula.** macOS: one universal archive `slicefs-vX.Y.Z-macos-universal.tar.gz` for arm64 and x86_64. Linux: `on_linux` with `on_intel` and `on_arm` blocks pointing at the `-linux-x86_64-gnu` and `-linux-aarch64-gnu` archives. The `url`/`sha256` inside platform blocks is standard formula practice, but the Cookbook page I read does not document it [ASSUMED]; CI proves it. Set `version "X.Y.Z"` explicitly (the archive name has a `v`); `brew audit` may call a redundant version: check the audit output in CI [ASSUMED]. The Linux glibc binary needs glibc 2.34 or later [CITED: `docs/design/release-pipeline.md`: "They need glibc 2.34 or later"] and `fuse3` from the distro: put both in `caveats` for Linux (Homebrew's `libfuse` cannot install a setuid `fusermount3` [ASSUMED]). The archive has one top folder `slicefs-vX.Y.Z-<platform>/` [VERIFIED: `scripts/release/package.sh:10`: "The archive has one top folder slicefs-V-PLATFORM/"], and Homebrew strips a single top folder [ASSUMED].
- **Man pages and completions.** The archive holds `slicefs.1`, `man/*.1`, `completions/slicefs.bash`, `completions/_slicefs`, `completions/slicefs.fish` [VERIFIED: `scripts/release/package.sh:10-13` header: "slicefs.1, completions/slicefs.bash, completions/_slicefs, completions/slicefs.fish, man/*.1. check-archive.sh checks the same list."]. Install with `man1.install`, `bash_completion.install`, `zsh_completion.install`, `fish_completion.install` [CITED: Formula Cookbook and rubydoc: `man1` "Pathname for the directory where the formula's man1 pages should be installed"; completion directory helpers exist]. Rename the bash file to `slicefs` (`=> "slicefs"`).
- **`test do`.** The Cookbook says to avoid bare `--version`/`--help` tests and to assert real output [CITED: docs.brew.sh/Formula-Cookbook]. Use `assert_match "slicefs #{version}", shell_output("#{bin}/slicefs --version")` plus one no-mount command on a temp dir (the plan executor reads `slicefs --help` for the exact `seed`/`stats` shape; a mount cannot run in a Homebrew test sandbox).
- **Quarantine.** `curl` downloads made by Homebrew carry no `com.apple.quarantine` attribute [ASSUMED], so the formula needs no `xattr` text; the release notes carry the `xattr -d com.apple.quarantine` command for the downloaded archive (D-05, criterion 1).

**How the sha256 values reach `main` (answer to the order problem).** Nothing shows that the archives are reproducible (`package.sh:90` runs a plain `tar -czf`, and nothing in it fixes file times or ordering), so option (c) is out. Options:

| Option | Mechanism | Verdict |
|---|---|---|
| (a) follow-up PR | After publish, generate `Formula/slicefs.rb` from the published `SHA256SUMS`, open a PR to `develop`, then a second `develop` -> `main` PR (owner merges) | Fits D-06 and D-08. Cost: a window after publish in which `brew install` does not work. **Recommended.** |
| (b) formula as a release asset | Generate the formula in `assemble` and ship it | Adds a manifest name and an assemble step for no user benefit: Homebrew cannot install from a bare URL. Not recommended; the same script run on the published `SHA256SUMS` gives the same text. |
| (c) reproducible build | Know the values before the tag | Not available. |
| (d) workflow pushes the formula to `main` | The `publish` job commits to `main` | Breaks "executors never touch `main`" and D-06; needs a bypass-free write path. Ask the owner only if the window is unacceptable (Q-4). |

**Recommendation: (a), with a PR-time check.** One script, `scripts/release/formula.sh`, has three modes: `make VERSION SHA256SUMS [--base-url URL]` (writes the formula; the default base is `https://github.com/o2alexanderfedin/slicefs/releases/download/<tag>`), `verify FORMULA` (downloads each URL, compares sha256) and `--self-test`. Before the release, CI runs `make` with `--base-url file://<dir of the artifacts>` against the dry-run archives and installs the result from a temporary local tap. After the release, the formula PR touches `Formula/**`, and a new workflow `.github/workflows/brew-install.yml` (trigger: `pull_request` on `Formula/**` and `workflow_dispatch`; `contents: read` only) taps the checked-out PR tree (`brew tap o2alexanderfedin/slicefs <local path>`: taps can be "a plain directory" [CITED: docs.brew.sh/How-to-Create-and-Maintain-a-Tap]), installs the real release archive and runs the test. That PR check is part of `gh pr checks`, so the merge rule of D-08 covers it. The file `brew-install.yml` must be in the first `develop` -> `main` merge so that the `workflow_dispatch` run on `main` can prove the real tap command after the second merge.

**Testing the formula in CI before the release.** `brew install --formula ./path.rb`: the page of `brew install` I read does not say whether a local path is accepted, and I found no source that confirms it [ASSUMED unsupported]. Use a temporary tap instead: `brew tap-new --no-git local/slicefs-test` [CITED: docs.brew.sh/Manpage, option `--no-git`], copy the generated file to its `Formula/` directory, `brew install local/slicefs-test/slicefs`. That a `file://` URL works in a formula `url` is [ASSUMED]; the first tracer task proves it on `macos-latest` (arm64) and `ubuntu-24.04`. Gate: macOS arm64, macOS x86_64 (`macos-15-intel`, the runner name already used at `release-macos.yml:52`), Linux x86_64. Report only: Linux aarch64 (`ubuntu-24.04-arm`; Homebrew may be absent there [ASSUMED]). `brew audit --strict` on the tap formula is useful but may flag prebuilt-binary style; run it, read the output once, then decide which flags are gates (do not assume).

### R-4: GHCR and the image

- **Permission.** The push job needs `permissions: packages: write` (plus `contents: read`) and the job token as the password; the package is linked to the workflow's repository [CITED: docs.github.com/en/packages/managing-github-packages-using-github-actions-workflows/publishing-and-installing-a-package-with-github-actions]. Add the label `org.opencontainers.image.source=https://github.com/o2alexanderfedin/slicefs` in the Dockerfile so the link is explicit [CITED: docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry].
- **Default visibility: the official pages disagree.** One page says "When you first publish a package, the default visibility is private." The other says "The package inherits the visibility and permissions model of the repository where the workflow is run" [CITED: both pages above]. Treat it as private until shown otherwise [ASSUMED]. A bare `curl https://ghcr.io/v2/o2alexanderfedin/slicefs/tags/list` returned 401 on 2026-12-13, and `gh api /users/.../packages?package_type=container` returned 403 (needs `read:packages`): both are no observation, not proof that no package exists. Q-3 stays an owner checkpoint: after the first push, check an anonymous pull; if it fails, the owner changes the package visibility to Public in the GitHub package settings (UI; I found no REST call for it [ASSUMED]).
- **Multi-arch.** Build and test natively per architecture in `release-dist.yml` (`ubuntu-24.04` for amd64, `ubuntu-24.04-arm` for arm64, no QEMU, no push). The release-only push job builds both platforms on one runner with QEMU and pushes one manifest list (`docker/setup-qemu-action`, `docker/setup-buildx-action`, `docker/login-action`, `docker/build-push-action`; latest releases v4.4.0, v4.4.1, v4.8.0 and v7.4.0 [VERIFIED: `gh api repos/docker/<action>/releases/latest`, 2026-12-13]). QEMU only runs the one `apt-get install` layer; the binary comes from the checked archives. Docker's page lists QEMU on one runner and native runners as the two supported ways [CITED: docs.docker.com/build/ci/github-actions/multi-platform/]. Native build and push-by-digest with a manifest merge would make the tested bytes equal the pushed bytes but needs two more write jobs; take it only if the post-push check below fails.
- **Build input.** One Dockerfile with `ARG TARGETARCH` and `COPY ${TARGETARCH}/slicefs`, a build context made by the script from the two glibc archives (`x86_64` -> `amd64`, `aarch64` -> `arm64`). In the push job take the archives from the `dist` artifact and run `sha256sum -c` on them first, so the image holds the attested bytes. Base: Debian slim plus `fuse3`, `--no-install-recommends`, as the smoke image does (`scripts/release/smoke/Dockerfile.debian:5-8`: `FROM debian:bookworm-slim` / `apt-get install -y --no-install-recommends fuse3 ...`). Debian 13 is the current stable [ASSUMED]; prefer `debian:trixie-slim` for the image and test the floor (glibc 2.34 minimum) in the package tests, not in the image. `ENTRYPOINT ["slicefs"]`, `CMD ["--help"]`.
- **Dry run.** No push in any run that is not a release (no tag, no untagged or test tag). A dry-run push would create the package (private by default) from a non-release run and would need a second write job with a looser gate. The price: the first real push is also the first proof of the permission. It is recoverable: a failed `image-push` job after `publish` leaves a published release and no image, and "Re-run failed jobs" repeats only that job [ASSUMED: a re-run of a `workflow_dispatch` job keeps `GITHUB_REF`/`GITHUB_SHA`, so the guard passes]. The probe of R-1 does not cover GHCR; a one-off manual probe push from a branch would create the package early. Do not do it unless the owner asks.
- **Tests (before the draft, in `release-dist.yml`).** For each architecture: `docker run --rm IMAGE --version` equals `slicefs <V without v>`; `fusermount3 -V` works; and the #194 criterion "mounts a store in a container started with those flags": `docker run --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined` with a seeded store and a mount, a write and a read (the flags and the 45 s container-age wait are those of `scripts/release/smoke-linux.sh`; reuse `scripts/docker-linux-test/mt-linux.sh` only if the image has its tools, otherwise a short script of its own).
- **After the push (in the push job).** Pull each platform by digest (arm64 under QEMU with `--platform linux/arm64`) and run `--version`; print the manifest-list digest in the job summary. The image is not a release file and not in `SHA256SUMS` (a registry object has no file); the notes (written before the draft) name the tags only, never a digest.

### R-5: job graph, checker and scripts

See "Architecture Patterns" and the plan split. Short form: new reusable `release-dist.yml` (no write permission), one new job `dist` in `release.yml`, `assemble` and `draft`/`tag`/`publish` need it, one new write job `image-push` after `publish`; `manifest.sh` gains four names; `check-workflow.py` gets a push-job rule; the notes get an Install section; `publish.sh` and `make-notes.sh` both list the headings.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Build `.deb`/`.rpm` | CI build job (`release-dist.yml`) | `scripts/release/` scripts | One tool (`nfpm`) reads the release archives; no compile |
| Test packages | CI containers (Debian, Ubuntu, Fedora, Rocky) | arm runners for aarch64 | Clean-image proof is the success criterion |
| Formula text and sha256 | `scripts/release/formula.sh` | CI brew job, `brew-install.yml` | The generator is offline-testable; the checker runs Homebrew |
| Formula distribution | Git (`Formula/` on `main`) | GitHub release assets (archives) | The tap reads the default branch |
| FUSE-T presence on macOS | Homebrew `Requirement` / caveats | docs | A formula cannot depend on a cask |
| Image build/test | CI per-arch runners | Docker | Native arch tests, no push |
| Image push and visibility | Release-only job `image-push` | Owner (GHCR package settings) | Needs `packages: write`; visibility is a UI step |
| Tag creation right | Repository ruleset (bypass actor) | `publish.sh` guard, `plan.sh` | The ruleset is the lock; the scripts are guards |
| Release notes Install text | `make-notes.sh` | `docs/user/install.md` | Notes are generated from repo sources |

## Standard Stack

### Core
| Tool | Version | Purpose | Why standard |
|---------|---------|---------|--------------|
| nfpm | v2.49.0 (pin; sha256 below) | one config makes the `.deb` and `.rpm` from files of the extracted archive | no Cargo metadata coupling, no second compile, exact output file name with `-t` |
| Homebrew (on runners) | 7.0.17 (runner image) | formula install test | the platform the user has |
| Docker + Buildx + QEMU actions | `docker/build-push-action` v7.4.0, `setup-buildx-action` v4.4.1, `setup-qemu-action` v4.4.0, `login-action` v4.8.0 | multi-arch push | documented pattern |
| `actions/attest-build-provenance` | v4 (already used; latest v4.2.2) | attests every file in `SHA256SUMS`, so the packages are covered with no change | existing step `attest` |

nfpm pin [VERIFIED: GitHub release `v2.49.0` `checksums.txt`, fetched 2026-12-13]:
`2afaa5ffb5e3493402e31e7c67a5a1fb42133e3f66fc315ca0051934125561c7  nfpm_2.49.0_Linux_x86_64.tar.gz` and
`d4eee71839e92c68cbd3b101640bad32d2856fc551acae0635be9118e48c9d9c  nfpm_2.49.0_Linux_arm64.tar.gz`.
v2.49.0 was published 2026-11-12; v2.49.2 (2026-12-12) and v2.49.1 (2026-12-09) are days old [VERIFIED: `gh api repos/goreleaser/nfpm/releases`]. The release also ships `checksums.txt.sigstore.json`. The executor re-fetches `checksums.txt`, compares with the values above, and fails on a difference. CLI [CITED: nfpm.goreleaser.com/docs/cmd/nfpm_package/]: `nfpm package -f <config> -p deb|rpm -t <file or folder>`; "`-t` where to save the generated package (filename, folder or empty for current folder)". Config [CITED: nfpm.goreleaser.com/docs/configuration/]: `arch` uses Go names (`amd64`, `arm64`) "translated to the platform-specific equivalent"; env vars are expanded in fields; `version` must not start with `v`; `version_schema: semver` is the default and strips a `v`; `contents` entries take `src`, `dst`, `file_info.mode` (octal, `0644` form); `overrides` set per-format values (`depends` differs by format); deb and rpm compression options exist; internal mtimes default to `$SOURCE_DATE_EPOCH` if set. That arm64 becomes rpm `aarch64` is [ASSUMED] (the page does not say it); the arm package test proves it. Sketch (indicative, [ASSUMED] until run):

```yaml
name: slicefs
arch: ${ARCH}            # amd64 | arm64
version: ${VERSION}      # no v
release: "1"
maintainer: ...          # owner-named, see Open Questions
contents:
  - { src: ${SRC}/slicefs,                dst: /usr/bin/slicefs,                                   file_info: { mode: 0755 } }
  - { src: ${SRC}/slicefs.1.gz,           dst: /usr/share/man/man1/slicefs.1.gz,                   file_info: { mode: 0644 } }
  - { src: ${SRC}/completions/slicefs.bash, dst: /usr/share/bash-completion/completions/slicefs }
  - { src: ${SRC}/completions/slicefs.fish, dst: /usr/share/fish/vendor_completions.d/slicefs.fish }
overrides:
  deb: { depends: [ "fuse3", "libc6 (>= ${MIN_GLIBC})" ], contents: [ zsh at /usr/share/zsh/vendor-completions/_slicefs ] }
  rpm: { depends: [ "fuse3", "glibc >= ${MIN_GLIBC}" ], contents: [ zsh at /usr/share/zsh/site-functions/_slicefs ] }
```
Gzip the man pages in the script before packing (nfpm does not [ASSUMED]); put the `man/*.1` pages in too. `MIN_GLIBC` is the measured value, read from the `min-glibc-<platform>.txt` files that the gnu legs upload inside their `pkg-linux-<arch>-gnu` artifacts (`.github/workflows/release-linux.yml` step "Minimum glibc (gnu)": `echo "${line#MINGLIBC }" > "dist/min-glibc-$PLATFORM.txt"`). Package file paths for zsh differ between Debian and Fedora; the distro paths above are [ASSUMED].

### Supporting
| Tool | Version | Purpose | When |
|---------|---------|---------|------|
| `jq`, `bash` 3.2-safe scripts | existing | all new scripts | rules of `scripts/release/common.sh:3-6`: no mapfile, no declare -A, no sed -i, no readlink -f, hash with `sha256_of` |
| `dpkg-deb`, `rpm` inside containers | distro | `-I`/`-c`/`-qpl` checks | tests run in containers, never on the host (see #462) |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| nfpm | `cargo-deb` 3.8.0 and `cargo-generate-rpm` 0.21.1 (as #193 says) | Both can skip the build (`cargo deb --target=… --no-build`; cargo-generate-rpm "does not compile your code" and reads `[package.metadata.generate-rpm]`) [CITED: their READMEs], but both read assets and version from `Cargo.toml` and expect files under `target/<triple>/release/`; two tools, two configs inside `crates/slicefs-cli/Cargo.toml`, and the man/completion files must be copied into `target/`. nfpm needs one YAML. Chosen: nfpm. The issue text (#193) is stale on tool names; say so in the PR. |
| Local-file brew test | `brew install --formula ./x.rb` | Unconfirmed; local tap is confirmed to the extent that `brew tap-new` and plain-directory taps are documented |
| QEMU push | native build + push by digest + manifest merge | exact tested bytes, but two more write jobs |

**Installation (CI only):** `curl -fsSL -o nfpm.tar.gz https://github.com/goreleaser/nfpm/releases/download/v2.49.0/nfpm_2.49.0_Linux_<x86_64|arm64>.tar.gz`, `sha256sum -c`, `tar -xzf`. The job runs on `ubuntu-24.04` (the tool does not run package scripts, so one runner makes all four files).

**Version verification:** actions versions and nfpm versions above were read from `gh api` on 2026-12-13.

## Package Legitimacy Audit

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| cargo-deb | crates.io | since 2017-07 | 28,519/wk | github.com/kornelski/cargo-deb | OK (`gsd-tools query package-legitimacy check`) | Considered, not used |
| cargo-generate-rpm | crates.io | since 2020-10 | 13,603/wk | github.com/cat-in-136/cargo-generate-rpm | OK (same seam) | Considered, not used |
| nfpm | none (Go binary from GitHub Releases) | repo since 2018-01 | n/a | github.com/goreleaser/nfpm | The seam covers npm, PyPI and crates only: **not covered** | Chosen. Pin the version, verify `checksums.txt` as above. Tag `[ASSUMED]` for "is the intended tool"; the planner adds a `checkpoint:human-verify` on the pin in the PR review (the owner reviews the PR anyway). |
| docker/login-action, setup-buildx-action, setup-qemu-action, build-push-action | GitHub Actions | official `docker/` org | n/a | github.com/docker/* | not covered by the seam | Pin by major tag as the repo does for other actions (`actions/checkout@v4`); versions read from `gh api` |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none. Metadata note: the package metadata needs a few text fields (maintainer, homepage and one more field whose value the repo root files define); the owner names them in the PR review (Open Question Q-6).

## Architecture Patterns

### System Architecture Diagram

```
workflow_dispatch / PR
        |
      plan ──► check (version, free tag, crash gate on release)
        |            |
        |   audit  tests  safety  assets
        |            \      |       /
        |        linux (4 archives + min-glibc)      macos (1 universal archive)
        |            |                    |
        |        reports  bench           |
        |            \____ dist (NEW, release-dist.yml, no write) ____/
        |                  ├ packages: nfpm on pkg-linux-{x86_64,aarch64}-gnu -> 4 files -> artifact pkg-packages
        |                  ├ packages-test: deb in debian:12 / ubuntu:22.04 / ubuntu:24.04, rpm in fedora / rockylinux:9,
        |                  │               x86_64 on ubuntu-24.04, aarch64 on ubuntu-24.04-arm
        |                  ├ image (matrix amd64, arm64): build from the gnu archive, `--version`, FUSE mount; NO push
        |                  └ brew (matrix): formula.sh make --base-url file://..., local tap, FUSE-T cask, install, test
        v
     assemble (pkg-* incl. pkg-packages, reports) -> SHA256SUMS (13 files) -> notes (with ## Install) -> publish.sh check-only
        |
     attest (full runs: every file in SHA256SUMS)
        |
 release only (needs every non-write job):  draft -> tag -> publish -> image-push (NEW; packages: write)
                                                                      │  QEMU multi-arch push, anonymous-pull check, --version by digest
        after the run (human): formula PR -> develop, develop -> main PR #2, brew-install.yml dispatch on main
```

### Recommended Project Structure
```
Formula/slicefs.rb                      # added by the post-release PR only (never before the release)
scripts/release/
├── formula.sh                          # make | verify | --self-test (header "# self-test: offline")
├── packages.sh                         # archives -> 4 files with nfpm; names from manifest.sh
├── packaging/nfpm.yaml                 # one config, env-expanded
├── test-package.sh                     # install in a clean container and check
├── image.sh                            # build | test | push (push has its own guard, copy of publish.sh guard)
├── image/Dockerfile                    # ARG TARGETARCH; COPY ${TARGETARCH}/slicefs
├── testdata/{formula,packages,image}/  # fixtures for the self-tests
.github/workflows/
├── release-dist.yml                    # NEW reusable workflow, contents: read only
└── brew-install.yml                    # NEW: PR on Formula/** and workflow_dispatch; read only
docs/user/install.md                    # NEW (issue #162 asks for this name)
```
Keep the new files under `scripts/release/**` so the `pull_request` path filter of `release.yml` already triggers on them (rule R10). `brew-install.yml` is not a `release*.yml`; it has its own path filter.

### Pattern 1: one more reusable workflow, no write permission
**What:** `release-dist.yml` is `on: workflow_call` with the same inputs as `release-linux.yml` (`version`, `full`, `release`), top-level `permissions: contents: read`, no job-level write. `check-workflow.py` already forces R1, R2 and R7 on any `release-*.yml` it finds through `uses:` (R8).
**Source:** `scripts/release/check-workflow.py` header rules R1, R2, R8 (read this session).

### Pattern 2: a gated push job (new rule)
**What:** `image-push` has `if: needs.plan.outputs.release == 'true'`, `needs` = every other job including `draft`, `tag` and `publish`, `permissions: { contents: read, packages: write }`, and one step that runs `scripts/release/image.sh push`, whose first code is a guard identical to `publish.sh` (`GITHUB_ACTIONS=true`, `GITHUB_EVENT_NAME=workflow_dispatch`, `GITHUB_REF=refs/heads/main`, `MODE=release`) with a self-test that each refusal leaves the docker stub log empty.
**Checker changes** (all in `scripts/release/check-workflow.py` and its `good` fixture): today `WRITE_JOBS = ("draft", "tag", "publish")` and `RELEASE_IF = "needs.plan.outputs.release == 'true'"` (lines 229-230); R2 allows only `contents: write` there, and only `attest` may have exactly `id-token` and `attestations`; R4 makes each write job need `non_write`, which is every job not in `WRITE_JOBS` (lines 303-312). Add `PUSH_JOB = "image-push"`: R2 allows exactly `{"packages"}` for it and nowhere else (a job of a `release-*.yml` with `packages: write` stays an R2 failure; keep and extend that self-test case); R3 applies to it; R4: `non_write` excludes it, and it needs `non_write` plus `draft`, `tag`, `publish`; the success line and its self-test string `WORKFLOW ok jobs=8 write=draft,publish,tag` (line 394) change; add fixture jobs `dist` and `image-push` to `scripts/release/testdata/workflows/good/.github/workflows/release.yml` and a `release-dist.yml` fixture if R8 needs one. Update the header comment of `release.yml` ("Only the jobs draft, tag and publish have the write permission") and `docs/design/release-pipeline.md` ("A failed real run leaves at most a draft and a tag").

### Pattern 3: names of the new release files (manifest stays a function of the tag)
`scripts/release/manifest.sh:44-54` today prints, in order [VERIFIED by Read]:
```
slicefs-$v-macos-universal.tar.gz
slicefs-$v-linux-x86_64-musl.tar.gz
slicefs-$v-linux-aarch64-musl.tar.gz
slicefs-$v-linux-x86_64-gnu.tar.gz
slicefs-$v-linux-aarch64-gnu.tar.gz
(not --pr:) safety-reports-$v.tar.gz   SAFETY-REPORT.md
slicefs-$v.cdx.json
SHA256SUMS
```
Add four names with the same `v` form so the regex and the pre-release case stay trivial (recommended, reversible): `slicefs-$v-linux-x86_64.deb`, `slicefs-$v-linux-aarch64.deb`, `slicefs-$v-linux-x86_64.rpm`, `slicefs-$v-linux-aarch64.rpm` (13 names in a full run, 11 in `--pr`). The package metadata holds the real version (`2.6.0`; for a pre-release `v2.6.0-rc.1` nfpm's semver handling gives `2.6.0~rc.1` in deb [ASSUMED]; the self-test uses the existing `v1.2.3-rc.1` case). Pass explicit `-t <exact name>` to nfpm. Upload the four files as one artifact named `pkg-packages`: `assemble.sh` copies every file from `in/pkg-*` (`assemble.sh:99-101`: `for src in "$in"/pkg-* "$in"/report-sbom "$in"/report-safety; do` ...) and `assemble` fails on a name not in `manifest.sh`, so no `assemble.sh` code change is needed, only its self-test fixture `mkin`. Do not name test artifacts `pkg-*` (they would be copied into `dist`); use `image-test-*` and `brew-test-*`.

### Pattern 4: release notes Install section
`make-notes.sh:248` is `NOTES_HEADINGS="## What is new|## Store format|## Runtime needs|## Build|## Verify|## Safety gates|## Benchmarks"` and `publish.sh:31` is `NOTES_HEADINGS="## Store format|## Runtime needs|## Build|## Verify|## Safety gates|## Benchmarks"` (both read this session). A new `## Install` section needs: the heading in both lists, both self-test fixtures (`publish.sh` builds its notes with a printf of the headings; `make-notes.sh` has its own cases), and an assertion that the text has the exact command `xattr -d com.apple.quarantine` (criterion 1). Content: Homebrew (`brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs`, `brew install o2alexanderfedin/slicefs/slicefs`, FUSE-T cask first on macOS); `.deb` (`sudo apt install ./slicefs-vX.Y.Z-linux-x86_64.deb`) and `.rpm` (`sudo dnf install ./...rpm`); `docker run --rm --device /dev/fuse --cap-add SYS_ADMIN ghcr.io/o2alexanderfedin/slicefs:vX.Y.Z ...`; the quarantine command for the archive. The notes are written before the draft: they must not name an image digest, and they will name the brew command a few hours before `Formula/slicefs.rb` is on `main`; say in the notes' Homebrew line that the formula is added right after the release is published, or accept the gap and edit the notes after (`gh release edit` by the owner). Decide in Q-4.

### Anti-Patterns to Avoid
- **A separate workflow on `release: published` or `push: tags`:** does not start (R-2).
- **`apt-get update` on a hosted runner in a new job:** #462 (403 from an unrelated package list) can fail it; do package work inside containers or with a downloaded tool.
- **Artifacts named `pkg-*` that are not release files:** `assemble.sh` copies them.
- **`brew install --formula ./file.rb` as the only test:** unconfirmed; use a local tap.
- **A tag or release step in a plan executor's task:** D-08.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| `.deb` / `.rpm` writing | `ar`/`rpmbuild` scripts | `nfpm` | field rules, arch names, compression, modes |
| Multi-arch manifest | manual `docker manifest` calls | `docker/build-push-action` with `platforms` | documented path |
| FUSE-T dependency | a custom installer step in the formula | `Requirement` + message (or caveats) | formulae cannot depend on casks |
| sha256 of the archives for the formula | recomputing from rebuilt archives | the published `SHA256SUMS` (and `formula.sh verify` by download) | the bytes users get |
| Release write logic for images | ad hoc `docker push` in a workflow step | `image.sh push` with the guard, in the one gated job | same owner rule as `publish.sh` |

**Key insight:** every new write step is guarded twice (job `if` plus script guard) and covered by `check-workflow.py`; anything outside that pattern is the failure mode the owner rule exists to prevent.

## Common Pitfalls

### Pitfall 1: the ruleset blocks the `tag` stage and the run leaves a draft
**What goes wrong:** the real run creates the draft, uploads all files, and the tag push is refused (bypass not accepted for the token). **Avoid:** the probe at the checkpoint before any release run (R-1); the fallback decided in advance. **Warning sign:** the probe's step 3 fails, or the PUT returns 422.

### Pitfall 2: `slicefs --version` fails in the formula test on macOS
**What goes wrong:** dyld cannot find `libfuse-t.dylib`. **Avoid:** install the FUSE-T cask before the formula test; the Requirement message tells users the same.

### Pitfall 3: tap trust
**What goes wrong:** `brew install slicefs` (short name) after tapping fails or asks for trust on Homebrew 6+. **Avoid:** the docs and the CI use the fully qualified name; never set `HOMEBREW_NO_REQUIRE_TAP_TRUST`.

### Pitfall 4: crash gate fails after a squash merge of `develop` into `main`
**What goes wrong:** `crash-gate.sh` needs the head of the newest completed `crash.yml` run on `develop` to be "identical" or "ahead" in the compare to the release SHA (`scripts/release/crash-gate.sh:5-8`). `main` has no commit that `develop` lacks [VERIFIED: `git rev-list --count origin/develop..origin/main` gave 0], so a merge-commit PR (or fast-forward) keeps `develop` commits as ancestors; a squash merge would not. **Avoid:** the plan tells the owner to merge the `develop` -> `main` PR with a merge commit. Also: a newer failed `crash.yml` run on `develop` fails the gate (it reads the newest completed run only).

### Pitfall 5: `dry-run.sh` refuses `main`
`scripts/release/dry-run.sh` "never dispatches on main". A final dry run on `main` after the merge is therefore a plain `gh workflow run release.yml --ref main -f mode=dry-run` (mode dry-run writes no release object), with the before/after listing of releases and tags done by hand. The D-12 gate runs on `develop` with `dry-run.sh` before the merge.

### Pitfall 6: #462 fails the gate run
Open issue #462: `apt-get update` fails with 403 from `packages.microsoft.com` in the musl leg ("Install musl-tools", `release-linux.yml`). It was seen once (2026-12-11). Rule of the owner: a flake seen once gets a fix the same day, "Do not add a retry with a longer wait". Put a small fix plan in wave 1: update only the Ubuntu lists (or remove the extra list before the update), so that the full dry run and the real release do not depend on it.

### Pitfall 7: formula and notes are out of step after publish
The real release body names the brew command, but `Formula/slicefs.rb` reaches `main` only after the second `develop` -> `main` merge. Order of the last plan: release run -> verify release -> generate formula from the real `SHA256SUMS` -> PR to `develop` (`brew-install.yml` PR check) -> owner merges -> second PR to `main` -> owner merges -> `brew-install.yml` dispatch on `main` with the real tap command. Also change README's "No release is published yet" line (README.md lines 42 and 232) in the post-release docs PR, not before.

### Pitfall 8: the version bump is not in the plans
`release.yml` job `check` runs `check-version.sh tag "$VERSION"` in every run, so a dry run with `-f version=v2.6.0` fails until all crates say 2.6.0. A dry run with no version input uses `v` + the `slicefs-cli` version, now `v0.1.0`. Use that default for the D-12 gate on `develop` today; after the bump merges, one more dry run with `-f version=v2.6.0` is the last proof (Q-1). The bump touches 11 `Cargo.toml` files (line 3 of each) and `Cargo.lock` (15 lines `version = "0.1.0"`, not all of them workspace crates) [VERIFIED: grep]; builds use `--locked`, so a bump without `Cargo.lock` fails.

### Pitfall 9: the image push cannot be proven before the first real run
The package does not exist and may be private on first push (Q-3). The mitigations are the post-push pull-by-digest check, the anonymous-pull check by a human, and a recoverable job position (after `publish`).

### Pitfall 10: unsigned macOS archive, quarantine
`xattr -d com.apple.quarantine <file>` is the user step for a downloaded archive or the extracted binary (use `-r` on a folder); Homebrew-fetched files need none [ASSUMED]. The command goes in the notes and in `docs/user/install.md`.

### Pitfall 11: new scripts must run on bash 3.2 and BSD tools
`scripts/release/common.sh:3-6` lists the rules (no `mapfile`, no `declare -A`, no `${x,,}`, no `sed -i`, no `readlink -f`, no `stat -c`, no `date -d`, no `grep -P`; expand empty arrays as `${a[@]+"${a[@]}"}`). Each script needs the header `# self-test: offline|macos|none (<reason>)` on line 2 or 3 or `selftest.sh` fails (`scripts/release/selftest.sh:36`).

## Code Examples

### Formula skeleton (indicative; the first tracer task proves each line)
```ruby
# Source: Formula Cookbook (man1, completions, test do); Requirement pattern from github.com/gerard/ext4fuse/issues/66
class FuseTRequirement < Requirement
  fatal true
  satisfy(build_env: false) { File.exist?("/usr/local/lib/libfuse-t.dylib") }
  def message
    "FUSE-T is required. Run: brew install --cask macos-fuse-t/cask/fuse-t"
  end
end

class Slicefs < Formula
  desc "Deduplicating file system, mounted with FUSE"
  homepage "https://github.com/o2alexanderfedin/slicefs"
  version "2.6.0"
  on_macos do
    depends_on FuseTRequirement
    url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.6.0/slicefs-v2.6.0-macos-universal.tar.gz"
    sha256 "<from SHA256SUMS>"
  end
  on_linux do
    on_intel { url ".../slicefs-v2.6.0-linux-x86_64-gnu.tar.gz"  sha256 "..." }
    on_arm   { url ".../slicefs-v2.6.0-linux-aarch64-gnu.tar.gz" sha256 "..." }
  end
  def install
    bin.install "slicefs"
    man1.install "slicefs.1"
    man1.install Dir["man/*.1"]
    bash_completion.install "completions/slicefs.bash" => "slicefs"
    zsh_completion.install "completions/_slicefs"
    fish_completion.install "completions/slicefs.fish"
  end
  test do
    assert_match "slicefs #{version}", shell_output("#{bin}/slicefs --version")
  end
end
```

### Ruleset checkpoint, in order
```bash
gh api repos/o2alexanderfedin/slicefs/rulesets/29175082 > before.json          # read-back 1
# probe step 1 (negative control): push of tag v0.0.0-probe-N from the probe branch must be refused
gh api -X PUT repos/o2alexanderfedin/slicefs/rulesets/29175082 --input body.json
gh api repos/o2alexanderfedin/slicefs/rulesets/29175082 | jq '.bypass_actors'  # read-back 2
# probe step 3: push and delete of the probe tag must succeed
```

### Release dispatch (last plan, only after the owner confirms in that session)
```bash
gh workflow run release.yml --ref main -f mode=release -f version=v2.6.0
```
`plan.sh` stops any mode `release` off `refs/heads/main` and any release without a version (scripts/release/plan.sh `decide`).

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| Third-party tap formulae trusted by tapping | Explicit trust; fully qualified install trusts one formula | Homebrew 6.0.0 (2026-06-11) | Docs and CI use `o2alexanderfedin/slicefs/slicefs` |
| Formula `depends_on cask:` ideas | Not supported by design | closed as not planned, 2024-05 | `Requirement` or caveats |
| Rulesets: bypass only roles/teams | Apps, deploy keys, and an `exempt` mode (no audit entry) | 2025-09 changelog | use `always` |
| `#193` names `cargo-deb`/`cargo-generate-rpm` | `nfpm` from archives | this research | note in the PR that the issue text is stale |

**Deprecated/outdated:** `HOMEBREW_NO_REQUIRE_TAP_TRUST` (deprecated); #194 text "static musl binary" (D-09 overrides).

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | The API accepts `Integration` 15368 as a bypass actor on a user-owned public repo | R-1 | PUT returns 422; fallback (a) or (b); decided at the checkpoint |
| A2 | A `GITHUB_TOKEN` tag push is judged as the Actions app and bypassed | R-1 | `tag` stage fails after a draft exists; the probe shows this before the release |
| A3 | A `release` environment limited to `main` plus a `DeployKey` bypass works as fallback | R-1 | Fallback needs more design |
| A4 | First GHCR push creates a private package | R-4 | If public, Q-3 is moot; if private, owner UI step |
| A5 | `brew install ./local.rb` is unsupported; `file://` URLs work in a formula; `on_intel`/`on_arm` with `url`/`sha256` inside `on_linux` is valid | R-3 | First tracer task changes the test method |
| A6 | `Requirement` with `fatal true` works in a Homebrew 7 third-party tap formula | R-3 | Use caveats only |
| A7 | Explicit `version` is accepted by `brew audit`; Homebrew exists on `ubuntu-24.04-arm` | R-3 | Drop `version` or report-only Linux arm |
| A8 | nfpm maps `arm64` to rpm `aarch64`, takes an exact filename with `-t`, and does not gzip man pages | Standard Stack | Name or gzip steps change |
| A9 | Fedora and Rocky 9 provide `fuse3` with `fusermount3`; Rocky 9 has glibc 2.34 | packages tests | Drop Rocky or change the floor test |
| A10 | `debian:trixie-slim` is the current stable slim image | R-4 | Use `bookworm-slim` as the smoke image does |
| A11 | Homebrew-fetched archives carry no quarantine attribute | R-3 | Add the xattr text to the formula caveats |
| A12 | A re-run of failed jobs of a dispatched run keeps `GITHUB_REF` and passes the guard | R-4 | Recovery needs a second dispatch of a smaller workflow |
| A13 | Distro file paths for zsh completion (`/usr/share/zsh/vendor-completions/_slicefs`, `/usr/share/zsh/site-functions/_slicefs`) | packages | Wrong dir; package tests check the file lists |
| A14 | The tap directory is named `o2alexanderfedin/homebrew-slicefs` locally | R-3 | Cosmetic |

## Open Questions

1. **Q-1 (owner): the 2.6.0 bump PR.** Not found on 2026-12-13 (`gh pr list --state all --search` for "2.6.0" and "bump version" found no bump). Needs: 11 crate files and `Cargo.lock`. Release plan stops at the gate `check-version.sh tag v2.6.0` on `develop`.
2. **Q-2 (owner): what the Actions-app bypass means.** See R-1: any workflow with `contents: write` on any ref can create, move and delete `v*` tags; a collaborator with push access exists. Choose: (a) accept with tripwire rule R11 and the existing guards; (b) deploy-key bypass with a `main`-only environment (real lock, more work, changes `publish.sh tag`); (c) own GitHub App. Also needed before the PUT: the owner's explicit OK for the probe tag push and delete.
3. **Q-3 (owner): GHCR package visibility.** The first push may create a private package; making it Public is an owner UI step, then an anonymous `docker pull` check.
4. **Q-4 (owner, new): the window between publish and the formula.** Accept the gap (recommended), or allow the `publish` job to commit the formula to `main` (D-06 forbids touching `main` by executors; this would be the workflow). Also: edit the release notes after the formula merge, or word the Homebrew line to say the formula follows.
5. **Q-5 (owner, new): second `develop` -> `main` merge.** The formula needs one more merge after the release. The owner merges both with a merge commit.
6. **Q-6 (owner, new): package metadata.** Maintainer line and homepage for the packages, plus one more field that nfpm and the distros expect; the value comes from the repo root files. Name them in the PR review.
7. **Phase 50 close-out.** ROADMAP shows Phase 50 unchecked and no `50-VERIFICATION.md` exists. Everything merged (#417, #424, #425, #447, #456, docs #589 [VERIFIED: `gh pr view`]); the open-checkpoint of 50-02 is closed by D-04 and plan 50-06 ended with "keep the system allocator for musl". Recommendation: the gate plan runs the Phase 50 verification on the same dry run as D-12.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| `gh` | all plans | yes | authenticated (read calls worked) | none needed |
| Docker (OrbStack) on the dev Mac | local tests of packages and image | yes | server 29.8.2 (reports `amd64`) | arm64 tests run by emulation locally; native on CI runners |
| Homebrew on the dev Mac | formula tests | **no** (`brew` not found) | none | formula tests run only in CI (`macos-latest`, `macos-15-intel`, `ubuntu-24.04`); `formula.sh` self-test stays offline (text checks) |
| `nfpm`, `dpkg-deb`, `rpm` on the dev Mac | package tests | no | none | run inside containers (Linux tool in a container) |
| `ruby` (system) | optional syntax check of the formula | yes (`/usr/bin/ruby`) | system | CI `brew audit`/`brew style` |
| Homebrew on hosted runners | CI | yes | 7.0.17 (macOS 15 arm64 and Ubuntu 24.04 images) [CITED: runner-images READMEs] | none |
| `ubuntu-24.04-arm`, `macos-15-intel`, `macos-latest` | tests | yes (used in `release-linux.yml:44-58`, `release-macos.yml:49-52`) | | |
| FUSE-T cask on macOS runners | brew test | yes (`release-macos.yml:163`, runs green in 48741227686) | | |

**Missing dependencies with no fallback:** none. **With fallback:** local Homebrew (use CI).

## Validation Architecture

(Config: `.planning/config.json` has `workflow.nyquist_validation: true`.)

### Test Framework
| Property | Value |
|----------|-------|
| Framework | bash self-tests with `st_*` helpers (`scripts/release/common.sh`), `python3 -I scripts/release/check-workflow.py --self-test`; CI job `release-scripts` runs `bash scripts/release/selftest.sh` |
| Config file | none (a `# self-test:` header on line 2 or 3 of each script) |
| Quick run command | `bash scripts/release/<script>.sh --self-test` |
| Full suite command | `bash scripts/release/selftest.sh` (last line `SELFTEST ok files=<n>`) and `python3 -I scripts/release/check-workflow.py .github/workflows/release.yml` |

### Phase Requirements -> Test Map
| ID | Behavior | Test type | Automated command / evidence | File exists? |
|----|----------|-----------|------------------------------|--------------|
| V-1 (REL-06 c1) | Notes have the exact `xattr -d com.apple.quarantine` command and an Install section | unit | `bash scripts/release/make-notes.sh --self-test` (new case); in a dry run: `grep -F 'xattr -d com.apple.quarantine'` on artifact `release-meta/RELEASE-NOTES.md`; on the real release: `gh release view v2.6.0 --json body` | Wave 0: extend self-test |
| V-2 (REL-06 c2) | Formula text: URLs, sha256 = `SHA256SUMS`, platform blocks | unit | `bash scripts/release/formula.sh --self-test` | Wave 0 |
| V-3 | Formula installs and runs (local tap, FUSE-T cask first; negative case without it) | CI | job `brew` of `release-dist.yml`: run id with success on macOS arm64, macOS x86_64, Linux x86_64 | Wave 0 |
| V-4 (c2, real) | `brew tap o2alexanderfedin/slicefs <url>` then `brew install o2alexanderfedin/slicefs/slicefs` and `slicefs --version` on `main` after the second merge | CI | `gh workflow run brew-install.yml --ref main`; run id recorded | Wave 0 |
| V-5 (c3) | `.deb` and `.rpm` install in clean containers, `--version` right, `fuse3` pulled, files in place, both architectures | CI | job `packages-test`: `dpkg -L`/`rpm -ql`, `slicefs --version`, `fusermount3 -V`, remove | Wave 0 |
| V-6 | Package build deterministic names; manifest lists them | unit | `bash scripts/release/packages.sh --self-test`; `bash scripts/release/manifest.sh --self-test`; `bash scripts/release/assemble.sh --self-test` | Wave 0 |
| V-7 (c3) | Image prints the version and mounts a store with `--device /dev/fuse --cap-add SYS_ADMIN`, both architectures | CI | job `image` of `release-dist.yml` | Wave 0 |
| V-8 | Image push guard refuses outside a release from `main`; checker accepts the push job and rejects it elsewhere | unit | `bash scripts/release/image.sh --self-test`; `python3 -I scripts/release/check-workflow.py --self-test` (new cases: `packages: write` in a `release-dist.yml` job fails R2; `image-push` without the release `if` fails R3; missing `needs` fails R4) | Wave 0 |
| V-9 (REL-07 c4) | Full dry run on `develop` green with all channels; no release, no draft, no tag written | CI | `scripts/release/dry-run.sh develop` ending `DRYRUN ok ... conclusion=success releases=unchanged tags=unchanged write-jobs=skipped` | existing tool |
| V-10 | Version gate | script | `bash scripts/release/check-version.sh tag v2.6.0` exit 0 on `develop` | existing |
| V-11 | Crash gate | script | `ENFORCE=true bash scripts/release/crash-gate.sh develop <release SHA>` prints `CRASH ok run=<id> ...` | existing |
| V-12 | Ruleset bypass works, with a probe | manual (owner) | read-back of `bypass_actors`; probe run id: negative before, positive after | checkpoint plan |
| V-13 (c4) | Real release: all files, annotated tag on the `main` SHA, attestations | run evidence | `gh release view v2.6.0 --json isDraft,assets,tagName` (not draft; asset names equal `bash scripts/release/manifest.sh v2.6.0`); `git ls-remote --tags origin refs/tags/v2.6.0^{}` equals the release SHA; `gh attestation verify <file> -R o2alexanderfedin/slicefs`; `sha256sum -c SHA256SUMS` | n/a |
| V-14 | Image on GHCR | manual + job | anonymous `docker pull ghcr.io/o2alexanderfedin/slicefs:v2.6.0` then `docker run --rm ... --version`; job summary has the digest | n/a |
| V-15 (c5) | Issues closed | manual | `gh issue view N --json state` for #178-#190, #192-#195 closed; #191 open; #162, #163 closed as duplicates | n/a |
| V-16 (D-13) | First `storage-s3.yml` run on `main` | CI evidence | run id added to `.planning/milestones/v2.5-phases/42-reference-s3-backend/42-VERIFICATION.md` (item at its lines 95-98) | exists |

### Sampling Rate
- **Per task commit:** the quick `--self-test` of the touched script.
- **Per wave merge:** `bash scripts/release/selftest.sh` and `check-workflow.py` on `release.yml`; PR run of `release.yml` (mode `pr`) via `gh pr checks <N>` exit 0.
- **Phase gate:** a green full dry run on `develop` (V-9) before the release plan.

### Wave 0 Gaps
- [ ] `scripts/release/formula.sh` + `testdata/formula/` (V-2), `packages.sh` + `packaging/nfpm.yaml` + `test-package.sh` + `testdata/packages/` (V-5, V-6), `image.sh` + `image/Dockerfile` + `testdata/image/` (V-7, V-8)
- [ ] `release-dist.yml`, `brew-install.yml` (V-3, V-4)
- [ ] `make-notes.sh`, `publish.sh`, `manifest.sh`, `assemble.sh` self-test fixtures for the new names and the Install heading
- [ ] `check-workflow.py` cases and the `good` fixture for `dist` and `image-push`

## Security Domain

`security_enforcement` is absent from `.planning/config.json`: enabled.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | yes (CI identities) | job tokens with minimal permissions; `packages: write` only in `image-push`; no PAT |
| V4 Access Control | yes | ruleset bypass limited to the one actor; job `if` plus script guard; R11 tripwire; Q-2 fallback |
| V5 Input Validation | yes | version strings validated by the one regex (`VERSION_RE`); shell words rejected (existing self-test case `'v1.2.3;id'`); inputs reach `run:` only through `env:` (rule R7) |
| V6 Cryptography | yes | sha256 checks on the nfpm download (pinned), archives and formula; attestations by `attest-build-provenance`; no hand-rolled crypto |
| V10 Malicious code / supply chain | yes | pinned tool versions with checksums; pinned action majors; image built from the attested archives |

### Known Threat Patterns

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Another workflow or branch uses the Actions bypass to tag | Tampering/Elevation | R11 tripwire, repo default token read-only (verified), owner decision Q-2 (deploy key + environment) |
| Image pushed from a non-release run | Tampering | no push outside `image-push`; job `if` and `image.sh` guard; checker rule |
| Formula with a wrong sha256 on `main` | Tampering | `formula.sh verify` downloads and compares; PR check `brew-install.yml` |
| Malicious tap code runs with user rights | Elevation | tap trust (user installs the fully qualified formula); formula has no scripts beyond `install`/`test` |
| Release notes or docs leak a home path | Information disclosure | existing home-path checks of `docs-check.py`; keep new notes text static |

## Sources

### Primary (HIGH confidence)
- Repo files read this session: `scripts/release/{manifest,assemble,publish,package,check-workflow,check-binary,macos-check,crash-gate,make-notes,plan,dry-run,selftest,common}.sh/.py`, `.github/workflows/{release,release-linux,release-macos}.yml`, `docs/design/release-pipeline.md`, Phase 50 summaries and `deferred-items.md`.
- `gh api` read calls (2026-12-13): ruleset 29175082, rulesets list, `apps/github-actions`, repo settings, collaborators permissions, actions permissions, releases of `goreleaser/nfpm` and `docker/*`, runs of `release.yml` and `crash.yml`, PR states, issues #162, #163, #178, #191-#194, #462.

### Secondary (MEDIUM confidence, official docs, `[CITED]`)
- docs.github.com: REST rules, triggering a workflow, container registry, publishing with Actions
- docs.brew.sh: Taps, Tap-Trust, How-to-Create-and-Maintain-a-Tap, Formula-Cookbook, Manpage, rubydoc Formula
- github.com/Homebrew/brew/issues/17326 (formula cannot depend on a cask)
- nfpm.goreleaser.com: configuration, `nfpm package` command
- docs.docker.com multi-platform page; cargo-deb and cargo-generate-rpm READMEs
- runner-images READMEs (Homebrew 7.0.17)

### Tertiary (LOW confidence, community reports on the Actions-app bypass; the `websearch` and `webfetch` providers classify as LOW)
- github.com/serapeum-org/pyramids-lazy/issues/51, github.com/hossain-khan/social-sync/issues/31, github.com/pedrorezendefig/hospital-reunioes/issues/1011, github.com/shakenfist/development/issues/215, github.com/gerard/ext4fuse/issues/66

## Plan split (waves; no shared `files_modified` inside a wave)

Shared files: `release.yml`, `manifest.sh`, `check-workflow.py` (+ fixtures), `assemble.sh`, `make-notes.sh`, `publish.sh`, `docs/design/release-pipeline.md`. One plan owns them all (51-06). Plans 51-02..51-05 touch none of them.

| Wave | Plan | Owns (files) | Notes |
|------|------|--------------|-------|
| 1 | **51-01** ruleset bypass and probe (`autonomous: false`) | none in the repo (probe branch is thrown away) | `checkpoint:decision` Q-2 first; then probe step 1, PUT, read-back, probe step 3; fallback decided here, because option (a) deploy key changes `publish.sh tag` (plan 51-06 reads the outcome) |
| 1 | **51-02** formula | `scripts/release/formula.sh`, `scripts/release/testdata/formula/**`, `.github/workflows/brew-install.yml` | first tracer: the local-tap install in a throwaway workflow run; `formula.sh make/verify/--self-test` |
| 1 | **51-03** packages | `scripts/release/packages.sh`, `scripts/release/packaging/**`, `scripts/release/test-package.sh`, `scripts/release/testdata/packages/**` | local container tests on the dev Mac; nfpm pin and checksum |
| 1 | **51-04** image | `scripts/release/image.sh`, `scripts/release/image/**`, `scripts/release/testdata/image/**` | `build`, `test`, `push` with guard and refusal self-test (docker stub) |
| 1 | **51-05** #462 fix | `.github/workflows/release-linux.yml` | small; update only the lists the step needs |
| 2 | **51-06** wiring | `.github/workflows/release.yml`, `.github/workflows/release-dist.yml` (new), `scripts/release/{manifest,assemble,make-notes,publish,check-workflow}.sh/.py` and their self-test fixtures, `scripts/release/testdata/workflows/good/**` | `dist` job, `assemble`/`draft`/`tag`/`publish` needs, `image-push` job, 13 names, Install section, checker rules; PR run in mode `pr`, then `dry-run.sh <branch>` full dispatch (writes no release object) |
| 3 | **51-07** docs | `README.md`, `docs/user/install.md` (new), `docs/design/release-pipeline.md`, `docs/releases/whats-new.md` if needed, `scripts/docs-check.py` links | `af:plain`; `python3 -I scripts/docs-check.py pages` and `inbound`; keep the README platform row that `make-notes.sh` greps; leave "No release is published yet" for the post-release PR |
| 4 | **51-08** release readiness gate | `.planning` only (evidence) | V-9 on `develop` with `dry-run.sh develop`; V-10 (blocked until the bump, Q-1); V-11; Phase 50 verification; #462 closed; ends with `checkpoint:human-verify`: owner merges `develop` -> `main` (merge commit); then V-16 (`storage-s3.yml` run id into `42-VERIFICATION.md`) and an optional manual dry run on `main` with version `v2.6.0` |
| 5 | **51-09** the real release (`autonomous: false`) | none in code; a docs PR after the release | `checkpoint:human-verify` before `gh workflow run release.yml --ref main -f mode=release -f version=v2.6.0`; then V-13, V-14, GHCR visibility (Q-3), formula PR to `develop` (`formula.sh make` on the published `SHA256SUMS`, `formula.sh verify`, `brew-install.yml` PR check), second `develop` -> `main` merge by the owner, V-4, post-release docs (README line, REQUIREMENTS, ROADMAP, STATE), issue closing (V-15) with evidence per issue |

Issue closing list (V-15; D-07): close #178 after moving #191 out of it (edit the checklist, `gh issue edit`), close #179, #180, #181, #182, #183, #184, #185, #186, #187, #188, #189, #190, #192, #193, #194, #195 with the evidence on the real release (run id, asset list); leave #191 open (2027-11-18); close #162 and #163 as duplicates (they are in the "Product readiness" milestone). Do not close #462 as part of this list; it closes with its own fix PR.

## Metadata

**Confidence breakdown:**
- Standard stack: MEDIUM. nfpm choice and pins verified from the project's releases; CLI and arch mapping partly assumed (A8).
- Architecture: HIGH for the job graph and checker changes (read from the files); MEDIUM for Homebrew details (A5-A7).
- Pitfalls: HIGH for repo-derived ones; MEDIUM for Homebrew and GHCR behavior.
- R-1 mechanics: LOW for acceptance of the bypass (A1, A2): resolved only by the probe.

**Research date:** 2026-12-13
**Valid until:** 2026-12-20 for Homebrew, GHCR and action versions (fast-moving); repo facts valid until the next merge to `develop`.
