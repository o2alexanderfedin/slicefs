//! The name of this machine as the name of a branch.
//!
//! A writable mount writes the branch that is named after the host name, and
//! `--branch NAME` overrides it. The branch name is an engine key: the engine
//! writes the name into a file name or an object key, so the name has at most
//! 240 bytes, and a character other than `a-z 0-9 . _ -` counts as 3 of them.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// What the command line chose (`--branch`, `--local-dir`, `--machine-id-file`).
struct Selected {
    branch: Option<String>,
    local: Option<PathBuf>,
    machine_id_file: Option<PathBuf>,
}

/// Set by `main`, once. A process is one machine: the choice holds for its
/// whole life. (A test that plays two machines in one process sets it again
/// between the two; see [`select`].)
static SELECTED: RwLock<Option<Selected>> = RwLock::new(None);

/// Reads the choice (a poisoned lock holds a value that is still whole: the
/// writer only replaces it).
fn chosen<T>(f: impl FnOnce(&Selected) -> Option<T>) -> Option<T> {
    SELECTED.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(f)
}

/// The variable that names the machine id file when `--machine-id-file` is not
/// there.
pub const MACHINE_ID_FILE_VAR: &str = "SLICEFS_MACHINE_ID_FILE";

/// Sets the branch, the journal directory and the machine id file of every
/// command of this process. `main` calls it once. A second call replaces the
/// choice: a test that plays two machines of one store (each has its own
/// `--local-dir`) calls it between the two, and runs one such test at a time. A
/// test that does not call it gets the default branch and the default
/// directory.
pub fn select(branch: Option<String>, local: Option<PathBuf>, machine_id_file: Option<PathBuf>) {
    *SELECTED.write().unwrap_or_else(|e| e.into_inner()) = Some(Selected { branch, local, machine_id_file });
}

/// The branch that a command works on: `--branch`, else [`default_branch`].
pub fn selected_branch() -> io::Result<String> {
    match selected_branch_option() {
        Some(b) => Ok(b),
        None => default_branch(),
    }
}

/// The branch that `--branch` named (`None`: the host name).
pub(crate) fn selected_branch_option() -> Option<String> {
    chosen(|s| s.branch.clone())
}

/// The journal directory that `--local-dir` named (`None`: `local` in the
/// store directory).
pub fn selected_local() -> Option<PathBuf> {
    chosen(|s| s.local.clone())
}

/// The file that names the machine id: `--machine-id-file`, else the value of
/// `SLICEFS_MACHINE_ID_FILE`. The only read of that variable.
pub fn machine_id_file() -> Option<PathBuf> {
    machine_id_file_of(chosen(|s| s.machine_id_file.clone()).as_deref(), std::env::var_os(MACHINE_ID_FILE_VAR))
}

/// [`machine_id_file`] from the two values: the option wins over the variable,
/// and an empty variable is no value.
pub fn machine_id_file_of(option: Option<&Path>, var: Option<OsString>) -> Option<PathBuf> {
    option.map(Path::to_path_buf).or_else(|| var.filter(|v| !v.is_empty()).map(PathBuf::from))
}

/// The most bytes of a branch name that [`default_branch`] gives.
pub const MAX_BRANCH: usize = slicefs::host::MAX_BRANCH;

/// The host name as the name of a branch (see [`slicefs::host::default_branch`]).
pub fn default_branch() -> io::Result<String> {
    slicefs::host::default_branch()
}

/// The name of a branch from a host name (see [`slicefs::host::branch_of`]).
pub fn branch_of(host: &str) -> io::Result<String> {
    slicefs::host::branch_of(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_name_becomes_a_valid_branch_key() {
        assert_eq!(branch_of("Alexs-MacBook-Pro.local").unwrap(), "alexs-macbook-pro.local");
        assert_eq!(branch_of("web 1/a").unwrap(), "web-1-a");
        assert_eq!(branch_of("  node_7 ").unwrap(), "node_7");
        // The engine accepts the result.
        for host in ["Alexs-MacBook-Pro.local", "web 1/a", "node_7", "ünï"] {
            if let Ok(name) = branch_of(host) {
                assert!(storage::encode(&name).len() <= storage::MAX_KEY, "{name}");
            }
        }
    }

    #[test]
    fn the_option_wins_over_the_environment_variable() {
        let var = || Some(OsString::from("/var/file"));
        assert_eq!(machine_id_file_of(Some(Path::new("/opt/file")), var()), Some(PathBuf::from("/opt/file")));
        assert_eq!(machine_id_file_of(None, var()), Some(PathBuf::from("/var/file")));
        assert_eq!(machine_id_file_of(None, Some(OsString::new())), None);
        assert_eq!(machine_id_file_of(None, None), None);
    }

    #[test]
    fn a_bad_host_name_asks_for_the_option() {
        for host in ["", "   ", ".", "..", "---", &"a".repeat(MAX_BRANCH + 1)] {
            let e = branch_of(host).unwrap_err().to_string();
            assert!(e.contains("--branch NAME"), "{host:?}: {e}");
        }
        assert!(branch_of(&"a".repeat(MAX_BRANCH)).is_ok());
    }

    #[test]
    fn this_host_has_a_branch_name_or_a_clear_error() {
        match default_branch() {
            Ok(name) => assert!(!name.is_empty() && name.len() <= MAX_BRANCH),
            Err(e) => assert!(e.to_string().contains("--branch NAME"), "{e}"),
        }
    }
}
