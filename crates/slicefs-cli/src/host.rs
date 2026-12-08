//! The name of this machine as the name of a branch.
//!
//! A writable mount writes the branch that is named after the host name, and
//! `--branch NAME` overrides it. The branch name is an engine key: the engine
//! writes the name into a file name or an object key, so the name has at most
//! 240 bytes, and a character other than `a-z 0-9 . _ -` counts as 3 of them.

use std::io;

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
