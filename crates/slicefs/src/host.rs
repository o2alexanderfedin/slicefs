//! This machine: the name of its branch, and the ids that prove its leases.
//!
//! A writable mount writes the branch that is named after the host name, and
//! `--branch NAME` overrides it. The branch name is an engine key: the engine
//! writes the name into a file name or an object key, so the name has at most
//! 240 bytes, and a character other than `a-z 0-9 . _ -` counts as 3 of them.

use std::io;
use std::path::{Path, PathBuf};

use storage_engine::HostIds;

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

/// `system` with the machine id of `file` when `system` has none. A named file
/// is checked first, also when the system id wins: it must be outside the
/// store and outside the journal folder (canonical paths), and it must hold 32
/// hex digits. A bad file is an error that names its path and never its
/// content.
pub fn host_ids_from(system: HostIds, file: Option<&Path>, store: &Path, journal_dir: &Path) -> io::Result<HostIds> {
    let Some(file) = file else { return Ok(system) };
    let place = canonical(file);
    if place.starts_with(canonical(store)) || place.starts_with(canonical(journal_dir)) {
        return Err(io::Error::other(format!(
            "the machine id file {} is inside the store or its journal folder; a copy of that folder would carry the id; put the file outside both",
            file.display()
        )));
    }
    let text = storage_engine::liveness::read_small(file).ok_or_else(|| io::Error::other(format!("the machine id file {} cannot be read", file.display())))?;
    let id = HostIds::parse_machine(&text).ok_or_else(|| io::Error::other(format!("the machine id file {} does not hold 32 hex digits", file.display())))?;
    Ok(if system.has_machine() { system } else { system.with_machine(id) })
}

/// The path with its symlinks resolved. A part of the path that is not there
/// yet is kept as it is, after the canonical form of the nearest part that is.
pub fn canonical(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut rest = Vec::new();
    let mut at = abs.as_path();
    loop {
        if let Ok(c) = at.canonicalize() {
            return rest.iter().rev().fold(c, |p, name| p.join(name));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                at = parent;
            }
            _ => return abs,
        }
    }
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
    fn this_host_has_a_branch_name_or_a_clear_error() {
        match default_branch() {
            Ok(name) => assert!(!name.is_empty() && name.len() <= MAX_BRANCH),
            Err(e) => assert!(e.to_string().contains("--branch NAME"), "{e}"),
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
    fn a_machine_id_file_in_the_store_is_refused_and_a_good_one_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let (store, journal) = (dir.path().join("store"), dir.path().join("journal"));
        let inside = store.join("id");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(&inside, "0123456789abcdef0123456789abcdef").unwrap();
        let none = HostIds::new(None, None);
        assert!(host_ids_from(none.clone(), Some(&inside), &store, &journal).unwrap_err().to_string().contains("inside the store"));
        let good = dir.path().join("id");
        std::fs::write(&good, "0123456789abcdef0123456789abcdef\n").unwrap();
        assert!(host_ids_from(none.clone(), Some(&good), &store, &journal).unwrap().has_machine());
        let bad = dir.path().join("bad");
        std::fs::write(&bad, "not hex").unwrap();
        let e = host_ids_from(none.clone(), Some(&bad), &store, &journal).unwrap_err().to_string();
        assert!(e.contains("32 hex digits") && !e.contains("not hex"), "{e}");
        assert_eq!(host_ids_from(none.clone(), None, &store, &journal).unwrap().has_machine(), none.has_machine());
    }
}
