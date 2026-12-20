//! Build script for slicefs-cli.
//!
//! On macOS, emits a linker flag so the `slicefs` binary finds
//! `libfuse-t.dylib` at runtime without a manual `install_name_tool` step.
//! On other platforms (Linux, etc.) no link flag is emitted — the system FUSE
//! library is in standard linker search paths.
//!
//! On every platform it gives the compiler the facts of the build that
//! `slicefs report` prints: `SLICEFS_GIT_COMMIT` (the commit of the build, or
//! `unknown`), `SLICEFS_BUILD_TARGET` and `SLICEFS_BUILD_PROFILE`. It never
//! fails the build: a build with no git, or a copy of the crate in another
//! repository, records `unknown`.

use std::process::{Command, Stdio};

/// The folder of this crate in the repository, as `git rev-parse
/// --show-prefix` prints it.
const CRATE_PREFIX: &str = "crates/slicefs-cli/";

/// The number of hex digits of the commit that git gives.
const COMMIT_DIGITS: usize = 12;

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" {
        // rpath so the binary resolves libfuse-t.dylib from the FUSE-T
        // default install location (/usr/local/lib) at runtime.
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/local/lib");
    }

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SLICEFS_GIT_COMMIT");
    println!("cargo:rustc-env=SLICEFS_GIT_COMMIT={}", commit());
    for (name, var) in [("SLICEFS_BUILD_TARGET", "TARGET"), ("SLICEFS_BUILD_PROFILE", "PROFILE")] {
        println!("cargo:rustc-env={name}={}", std::env::var(var).unwrap_or_else(|_| "unknown".to_owned()));
    }
}

/// True when `s` is 7 to 40 hex digits.
fn is_commit(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The commit of the build: the variable `SLICEFS_GIT_COMMIT` when it is a
/// commit, else the first 12 hex digits of `git rev-parse HEAD` when this
/// crate is in its own repository, else `unknown`.
fn commit() -> String {
    if let Ok(given) = std::env::var("SLICEFS_GIT_COMMIT")
        && is_commit(&given)
    {
        return given.to_ascii_lowercase();
    }
    git_commit().unwrap_or_else(|| "unknown".to_owned())
}

/// The commit from git, and the `rerun-if-changed` lines of the files that
/// change at each commit and checkout. `None` when git does not run, or when
/// the crate is in another repository.
fn git_commit() -> Option<String> {
    let dir = std::env::var("CARGO_MANIFEST_DIR").ok()?;
    if git(&dir, &["rev-parse", "--show-prefix"])? != CRATE_PREFIX {
        return None;
    }
    let head = git(&dir, &["rev-parse", "HEAD"])?;
    if !is_commit(&head) {
        return None;
    }
    // A worktree has its own git folder with both files; `logs/HEAD` changes
    // at each commit and checkout.
    for file in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&dir, &["rev-parse", "--git-path", file]) {
            let path = std::path::Path::new(&path);
            let path = if path.is_absolute() { path.to_path_buf() } else { std::path::Path::new(&dir).join(path) };
            // A path that is not there (no reflog) would make cargo run the
            // script at each build (review IN-02).
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    Some(head[..COMMIT_DIGITS.min(head.len())].to_ascii_lowercase())
}

/// The trimmed stdout of `git ARGS` run in `dir`; `None` when git does not
/// run or fails.
fn git(dir: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).current_dir(dir).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8(out.stdout).ok()?.trim().to_owned())
}
