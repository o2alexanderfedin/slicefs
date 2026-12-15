//! The transition warnings of `seed` and `import` (#622, #623).
//!
//! A later release changes three forms of these commands:
//!
//! - `seed` and `import` will not make a store: `slicefs store create` makes it.
//! - `seed` and `import` will need `--name`.
//! - The first `seed` of a store will make a tag, not the branch of this host.
//!   Only `slicefs root create` and `slicefs root clone` will make a branch.
//!
//! This release does not change the behaviour: the stdout and the exit code
//! stay the same. A run that uses an old form writes one warning line for
//! each cause on stderr, after the checks of the store and before the tree
//! is written. [`warnings`] decides the lines; it gives each cause at most
//! once. Without `--name`, a seed into a store with no ref gets only the
//! branch warning: that line also tells to give `--name`.

use std::path::Path;

/// The command that warns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cmd {
    Seed,
    Import,
}

impl Cmd {
    fn name(self) -> &'static str {
        match self {
            Cmd::Seed => "seed",
            Cmd::Import => "import",
        }
    }

    fn operands(self) -> &'static str {
        match self {
            Cmd::Seed => "STORE SOURCE_DIR",
            Cmd::Import => "STORE INPUT",
        }
    }
}

/// The facts of a run that decide its warnings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) cmd: Cmd,
    /// The store had no header before the run: the run made the store.
    pub(crate) made_store: bool,
    /// The store had a ref (a branch or a tag) before the run.
    pub(crate) has_data: bool,
    /// The run has `--name`.
    pub(crate) named: bool,
}

/// One cause of a warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Warning {
    /// The run made the store.
    NewStore,
    /// The run has no `--name`.
    NoName,
    /// A seed with no `--name` into a store with no ref: it makes the branch
    /// of this host.
    HostBranch,
}

/// The warnings of `run`, each cause once, in the order of the lines.
pub(crate) fn warnings(run: Run) -> Vec<Warning> {
    let mut out = Vec::new();
    if run.made_store {
        out.push(Warning::NewStore);
    }
    match (run.cmd, run.named, run.has_data) {
        (_, true, _) => {}
        (Cmd::Seed, false, false) => out.push(Warning::HostBranch),
        _ => out.push(Warning::NoName),
    }
    out
}

/// The line of `w` for the command `cmd` on `store`. `branch` is the branch
/// that a seed with no `--name` makes ([`Warning::HostBranch`] only).
pub(crate) fn line(w: Warning, cmd: Cmd, store: &Path, branch: &str) -> String {
    let name = cmd.name();
    match w {
        Warning::NewStore => format!(
            "warning: slicefs {name} made a new store; a later release will refuse this: run \"slicefs store create {}\" first",
            store.display()
        ),
        Warning::NoName => format!(
            "warning: slicefs {name} without --name is deprecated; a later release will require --name: use \"slicefs {name} --name NAME {}\"",
            cmd.operands()
        ),
        Warning::HostBranch => format!(
            "warning: slicefs seed without --name makes the branch {} in a store with no branch and no tag; a later release will make a tag instead: use \"slicefs seed --name NAME STORE SOURCE_DIR\", and make a branch with \"slicefs root create\" or \"slicefs root clone STORE NAME\"",
            crate::roots::printable(branch)
        ),
    }
}

/// Writes the warnings of `run` on stderr. `branch` gives the branch of this
/// host, read only when a line names it; when it fails, the line is not
/// written (the seed then fails with that error).
pub(crate) fn warn(run: Run, store: &Path, branch: impl FnOnce() -> std::io::Result<String>) {
    let mut branch = Some(branch);
    for w in warnings(run) {
        let name = match w {
            Warning::HostBranch => match branch.take().map(|f| f()) {
                Some(Ok(b)) => b,
                _ => continue,
            },
            _ => String::new(),
        };
        eprintln!("{}", line(w, run.cmd, store, &name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(cmd: Cmd, made_store: bool, has_data: bool, named: bool) -> Run {
        Run { cmd, made_store, has_data, named }
    }

    /// The matrix of #622 and #623: each warning in its case only, and none
    /// in the new flow (`store create`, then `--name`).
    #[test]
    fn the_matrix() {
        use Warning::*;
        let cases = [
            // seed: no store, store with no ref, store with data
            (run(Cmd::Seed, true, false, false), vec![NewStore, HostBranch]),
            (run(Cmd::Seed, true, false, true), vec![NewStore]),
            (run(Cmd::Seed, false, false, false), vec![HostBranch]),
            (run(Cmd::Seed, false, false, true), vec![]),
            (run(Cmd::Seed, false, true, false), vec![NoName]),
            (run(Cmd::Seed, false, true, true), vec![]),
            // import: it never makes a branch
            (run(Cmd::Import, true, false, false), vec![NewStore, NoName]),
            (run(Cmd::Import, true, false, true), vec![NewStore]),
            (run(Cmd::Import, false, false, false), vec![NoName]),
            (run(Cmd::Import, false, false, true), vec![]),
            (run(Cmd::Import, false, true, false), vec![NoName]),
            (run(Cmd::Import, false, true, true), vec![]),
        ];
        for (r, want) in cases {
            assert_eq!(warnings(r), want, "{r:?}");
        }
    }

    /// Each line is one line, starts with `warning: `, names the command to
    /// use and says "a later release", with no version number.
    #[test]
    fn the_lines() {
        let store = Path::new("/s/store");
        for cmd in [Cmd::Seed, Cmd::Import] {
            for w in [Warning::NewStore, Warning::NoName, Warning::HostBranch] {
                let l = line(w, cmd, store, "host-a");
                assert!(l.starts_with("warning: slicefs "), "{l}");
                assert!(!l.contains('\n'), "{l}");
                assert!(l.contains("a later release will"), "{l}");
                assert!(!l.chars().any(|c| c.is_ascii_digit()), "no version number: {l}");
                assert!(l.contains("use \"slicefs ") || l.contains("run \"slicefs "), "{l}");
            }
        }
        assert_eq!(
            line(Warning::NewStore, Cmd::Seed, store, ""),
            "warning: slicefs seed made a new store; a later release will refuse this: run \"slicefs store create /s/store\" first"
        );
        assert_eq!(
            line(Warning::NoName, Cmd::Import, store, ""),
            "warning: slicefs import without --name is deprecated; a later release will require --name: use \"slicefs import --name NAME STORE INPUT\""
        );
        assert!(line(Warning::HostBranch, Cmd::Seed, store, "host-a").contains("makes the branch host-a in a store"));
    }

    /// The branch is read only for the branch line; a failed read drops that
    /// line.
    #[test]
    fn the_branch_is_read_only_when_needed() {
        let store = Path::new("/s");
        warn(run(Cmd::Seed, false, true, true), store, || panic!("not read"));
        warn(run(Cmd::Import, true, false, false), store, || panic!("not read"));
        let mut read = 0;
        warn(run(Cmd::Seed, true, false, false), store, || {
            read += 1;
            Err(std::io::Error::other("no host name"))
        });
        assert_eq!(read, 1);
    }
}
