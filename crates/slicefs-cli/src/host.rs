//! The name of this machine as the name of a branch.
//!
//! A writable mount writes the branch that is named after the host name, and
//! `--branch NAME` overrides it. The branch name is an engine key: the engine
//! writes the name into a file name or an object key, so the name has at most
//! 240 bytes, and a character other than `a-z 0-9 . _ -` counts as 3 of them.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The branch and the journal directory that the command line chose
/// (`--branch`, `--local-dir`), set once by `main`.
static SELECTED: OnceLock<(Option<String>, Option<PathBuf>)> = OnceLock::new();

/// Sets the branch and the journal directory of every command of this process.
/// A second call changes nothing. A test that does not call it gets the
/// default branch and the default directory.
pub fn select(branch: Option<String>, local: Option<PathBuf>) {
    let _ = SELECTED.set((branch, local));
}

/// The branch that a command works on: `--branch`, else [`default_branch`].
pub fn selected_branch() -> io::Result<String> {
    match SELECTED.get().and_then(|(b, _)| b.as_deref()) {
        Some(b) => Ok(b.to_owned()),
        None => default_branch(),
    }
}

/// The journal directory that `--local-dir` named (`None`: `local` in the
/// store directory).
pub fn selected_local() -> Option<&'static Path> {
    SELECTED.get().and_then(|(_, l)| l.as_deref())
}

/// The most bytes of a branch name that [`default_branch`] gives.
pub const MAX_BRANCH: usize = 240;

/// The host name as the name of a branch: lower case, and each character
/// other than `a-z 0-9 . _ -` becomes `-`. An empty name, a name of more than
/// [`MAX_BRANCH`] bytes, or a name that is only dots and dashes is an error,
/// and the text asks for `--branch`.
pub fn default_branch() -> io::Result<String> {
    branch_of(&host_name()?)
}

/// The name of a branch from a host name (the part of [`default_branch`] that
/// needs no system call).
pub fn branch_of(host: &str) -> io::Result<String> {
    let ask = |why: &str| io::Error::other(format!("the host name {host:?} is not a branch name ({why}); name the branch with --branch NAME"));
    let name: String = host
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') { c } else { '-' })
        .collect();
    // A name made of dots would be a path name like `.` or `..`.
    let name = name.trim_matches(|c| c == '.' || c == '-').to_string();
    if name.is_empty() {
        return Err(ask("it is empty"));
    }
    if name.len() > MAX_BRANCH {
        return Err(ask(&format!("it has {} bytes, the most is {MAX_BRANCH}", name.len())));
    }
    Ok(name)
}

/// The host name of the system (`gethostname`).
fn host_name() -> io::Result<String> {
    let mut buf = vec![0u8; 256];
    // SAFETY: `buf` is valid for `buf.len()` bytes, and `gethostname` writes
    // at most that many (it may not end the text with a NUL when the name is
    // that long: the buffer is searched for the end below).
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return Err(io::Error::other(format!("the host name cannot be read ({}); name the branch with --branch NAME", io::Error::last_os_error())));
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    Ok(String::from_utf8_lossy(&buf[..end]).into_owned())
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
