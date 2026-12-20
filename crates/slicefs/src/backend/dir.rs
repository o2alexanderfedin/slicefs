//! The steps of a store command that only a directory store has: the free
//! space of its disk ([`space`]), the probes of its directories, the line of
//! the `FORMAT` file of an older store, the checks of a new target directory
//! and the compare of two paths. These are free functions of the directory
//! backend, not methods of a backend trait: a command calls them only for a
//! store that is a directory, and a URL store does its own step.

use std::io::Read;
use std::path::Path;

use crate::header::FORMAT_FILE;

/// The directories that the engine makes when it opens a directory store,
/// `local` for its scratch space, `sindex` for the names of the store index,
/// and `badcopy` for the records of bad copies (#719). The engine makes
/// `sindex` and `badcopy` with their first key write only, so a store has
/// them or not, and no open requires them ([`has_engine_spaces`]).
pub const STORE_DIRS: [&str; 11] = ["pack", "snap", "name", "lease", "gc", "branch", "moved", "temp", "local", "sindex", "badcopy"];

/// The entries of [`STORE_DIRS`] that a store can lack and still be a store:
/// the scratch space, the folder of the store index, and the folder of the
/// records of bad copies.
const OPTIONAL_DIRS: [&str; 3] = ["local", "sindex", "badcopy"];

/// The first line of the `FORMAT` file in `dir` (the header of an older
/// SliceFS), from at most 256 bytes of the file. `None` when the file is not
/// there. Another read error is an error. For the refusal of an older store
/// (`header::read` and the create of a header).
pub fn old_format_line(dir: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let f = match std::fs::File::open(dir.join(FORMAT_FILE)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    f.take(256).read_to_end(&mut bytes)?;
    let end = bytes.iter().position(|&b| b == b'\n').unwrap_or(bytes.len());
    bytes.truncate(end);
    Ok(Some(bytes))
}

/// True when `dir` has the directory `name/` of the engine: it can hold a
/// header. A header read of any other directory opens nothing, so it makes
/// nothing there (`header::read`, `header::rehash_done`).
pub fn has_names(dir: &Path) -> bool {
    dir.join("name").is_dir()
}

/// True when `dir` has the directory `name/` or `branch/`: it can hold a tag
/// or a branch. With neither, `header::has_data` opens nothing.
pub fn has_name_or_branch(dir: &Path) -> bool {
    ["name", "branch"].iter().any(|d| dir.join(d).is_dir())
}

/// True when `dir` looks like a store: it has `pack/`, `name/` or `branch/`,
/// or the `FORMAT` file of an older store (the header check then refuses
/// it). For `content::require_store`, before gc, rehash, stats and scrub.
pub fn looks_like_store(dir: &Path) -> bool {
    matches!(probe_store(dir), Ok(true))
}

/// [`looks_like_store`] that keeps an access failure apart from "not a
/// store" (review WR-04): `Ok(true)` when `dir` looks like a store, `Ok(false)`
/// when each entry is not there (or a part of the path is not a directory),
/// and the error when an entry cannot be checked, for example with no
/// permission or a symlink loop. For `slicefs report`.
///
/// # Errors
///
/// The first error of a check that is not "not there".
pub fn probe_store(dir: &Path) -> std::io::Result<bool> {
    use std::io::ErrorKind;
    let mut failed = None;
    for (name, want_dir) in [("pack", true), ("name", true), ("branch", true), (FORMAT_FILE, false)] {
        match std::fs::metadata(dir.join(name)) {
            Ok(m) if m.is_dir() == want_dir && (want_dir || m.is_file()) => return Ok(true),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(e) => {
                failed.get_or_insert(e);
            }
        }
    }
    failed.map_or(Ok(false), Err)
}

/// True when each entry of `dir` is one of the [`STORE_DIRS`] (a directory)
/// or the lock file `lock-<space>` of one of them (a file that the engine
/// makes beside each space). A missing `dir` is an error. It only lists
/// `dir`, so it makes nothing. For `store create`: such a directory is a
/// store or a create that runs now or that a crash stopped; any other entry
/// is somebody's own. For `header::only_engine_leftovers` too (a rehash
/// target that a crash left).
pub fn only_engine_entries(dir: &Path) -> std::io::Result<bool> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let (name, kind) = (entry.file_name(), entry.file_type()?);
        let space = |d: &&str| if kind.is_dir() { name == **d } else { kind.is_file() && name.to_str() == Some(&format!("lock-{d}")) };
        if !STORE_DIRS.iter().any(space) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// True when `dir` has each space directory that the engine makes when it
/// opens a store (the [`STORE_DIRS`] but `local`, `sindex` and `badcopy`). An open of
/// such a directory makes no new directory in it. For `store create`: a store with
/// one more entry of its user (for example `.DS_Store` of macOS) is still a
/// store.
pub fn has_engine_spaces(dir: &Path) -> bool {
    STORE_DIRS.iter().filter(|d| !OPTIONAL_DIRS.contains(d)).all(|d| dir.join(d).is_dir())
}

/// True when `dir` is not there or has no entry. For the target of a rehash:
/// such a directory is a new store.
pub fn missing_or_empty(dir: &Path) -> std::io::Result<bool> {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => Ok(entries.next().is_none()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

/// True when the paths `a` and `b` are one directory: both resolve to a real
/// path (with the symlinks and `..` resolved), and the two are equal. A path
/// that is not there is never the same. For the check of rehash that the
/// target is not the source.
pub fn same_place(a: &Path, b: &Path) -> bool {
    std::fs::canonicalize(a).is_ok_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
}

/// The space of the disk that holds `path`: `statvfs`, and `statfs(2)` when
/// `statvfs` gives no block count (exFAT on macOS).
pub fn space(path: &Path) -> Option<(u64, u64, u64, u32)> {
    use std::ffi::CString;
    let path_cstr = CString::new(path.to_str()?).ok()?;
    // SAFETY: `statvfs` is a plain C struct; all zero bytes is a valid value.
    let mut sv: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path_cstr` is a NUL-terminated path that lives for the call; `sv`
    // is a valid, writable out pointer.
    let ret = unsafe { libc::statvfs(path_cstr.as_ptr(), &mut sv) };
    // Some filesystems (exFAT on macOS) return 0 for block counts via statvfs
    // even though space is available: they fall through to statfs(2), which
    // uses a different struct and often works.
    if ret == 0 && sv.f_blocks as u64 > 0 {
        let bsize = if sv.f_frsize > 0 { sv.f_frsize as u32 } else { 4096 };
        return Some((sv.f_blocks as u64, sv.f_bfree as u64, sv.f_bavail as u64, bsize));
    }
    // SAFETY: `statfs` is a plain C struct; all zero bytes is a valid value.
    let mut sf: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path_cstr` is a NUL-terminated path that lives for the call; `sf`
    // is a valid, writable out pointer.
    let ret2 = unsafe { libc::statfs(path_cstr.as_ptr(), &mut sf) };
    if ret2 == 0 && sf.f_blocks > 0 {
        let bsize = if sf.f_bsize > 0 { sf.f_bsize as u32 } else { 4096 };
        return Some((sf.f_blocks as u64, sf.f_bfree as u64, sf.f_bavail as u64, bsize));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::header::FORMAT_FILE;

    /// Review WR-04: a store, a folder that is not one, a path that is not
    /// there or that is a file give `Ok`; a symlink loop and (for a user that
    /// is not root) a folder with no permission give the error.
    #[test]
    fn probe_store_keeps_an_access_failure_apart() {
        let d = tempfile::TempDir::new().unwrap();
        assert!(!probe_store(d.path()).unwrap(), "an empty folder");
        assert!(!probe_store(&d.path().join("missing").join("x")).unwrap(), "not there");
        std::fs::write(d.path().join("afile"), b"x").unwrap();
        assert!(!probe_store(&d.path().join("afile")).unwrap(), "a file");
        std::fs::create_dir(d.path().join("name")).unwrap();
        assert!(probe_store(d.path()).unwrap() && looks_like_store(d.path()));
        let old = tempfile::TempDir::new().unwrap();
        std::fs::write(old.path().join(FORMAT_FILE), b"x").unwrap();
        assert!(probe_store(old.path()).unwrap(), "the FORMAT file of an old store");
        let looped = d.path().join("loop");
        std::os::unix::fs::symlink("loop", &looped).unwrap();
        assert!(probe_store(&looped).is_err(), "a symlink loop is not 'no store'");
        assert!(!looks_like_store(&looped));
        // Root passes a mode check, so only another user sees the denial.
        if crate::ctl::euid() != 0 {
            let shut = d.path().join("shut");
            std::fs::create_dir(&shut).unwrap();
            std::fs::create_dir(shut.join("pack")).unwrap();
            std::fs::set_permissions(&shut, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
            let got = probe_store(&shut).map_err(|e| e.kind());
            std::fs::set_permissions(&shut, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
            assert_eq!(got, Err(std::io::ErrorKind::PermissionDenied));
        }
    }

    /// The old format line: the first line of the FORMAT file (at most 256
    /// bytes), `None` with no file; another read error is an error.
    #[test]
    fn the_old_format_line_is_the_first_line_of_the_file() {
        let d = tempfile::TempDir::new().unwrap();
        assert_eq!(old_format_line(d.path()).unwrap(), None);
        assert_eq!(old_format_line(&d.path().join("missing")).unwrap(), None, "a missing directory has no file");
        std::fs::write(d.path().join(FORMAT_FILE), "slicefs-store 9 (x)\nnode y\n").unwrap();
        assert_eq!(old_format_line(d.path()).unwrap().as_deref(), Some(&b"slicefs-store 9 (x)"[..]));
        std::fs::write(d.path().join(FORMAT_FILE), vec![b'a'; 300]).unwrap();
        assert_eq!(old_format_line(d.path()).unwrap().map(|l| l.len()), Some(256), "at most 256 bytes are read");
        std::fs::write(d.path().join(FORMAT_FILE), "").unwrap();
        assert_eq!(old_format_line(d.path()).unwrap().as_deref(), Some(&b""[..]));
        let e = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(e.path().join(FORMAT_FILE)).unwrap();
        assert!(old_format_line(e.path()).is_err(), "a FORMAT that is a directory is a read error");
    }

    /// The store probes: `name/`; `name/` or `branch/`; and the probe of
    /// `require_store` (`pack/`, `name/`, `branch/` or the old FORMAT file).
    #[test]
    fn the_store_probes_look_for_the_engine_directories() {
        let d = tempfile::TempDir::new().unwrap();
        let missing = d.path().join("missing");
        for p in [d.path(), missing.as_path()] {
            assert!(!has_names(p) && !has_name_or_branch(p) && !looks_like_store(p), "{}", p.display());
        }
        for dir in ["pack", "name", "branch"] {
            let s = tempfile::TempDir::new().unwrap();
            std::fs::create_dir(s.path().join(dir)).unwrap();
            assert!(looks_like_store(s.path()), "{dir}");
            assert_eq!(has_names(s.path()), dir == "name", "{dir}");
            assert_eq!(has_name_or_branch(s.path()), dir != "pack", "{dir}");
        }
        let f = tempfile::TempDir::new().unwrap();
        std::fs::write(f.path().join("name"), b"").unwrap();
        assert!(!has_names(f.path()) && !looks_like_store(f.path()), "a file name/ is no directory");
        std::fs::write(f.path().join(FORMAT_FILE), b"x").unwrap();
        assert!(looks_like_store(f.path()), "an old FORMAT file is a store");
        assert!(!has_name_or_branch(f.path()));
        let g = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(g.path().join(FORMAT_FILE)).unwrap();
        assert!(!looks_like_store(g.path()), "a FORMAT directory is no FORMAT file");
    }

    /// The empty check: a missing and an empty directory are empty; a
    /// directory with any entry is not; a file is an error.
    /// The engine directories and their lock files are engine entries; any
    /// other entry, a lock file that is a directory, and a space that is a
    /// file are not.
    #[test]
    fn only_the_engine_directories_and_lock_files_are_engine_entries() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("name")).unwrap();
        std::fs::write(d.path().join("lock-name"), b"").unwrap();
        assert!(only_engine_entries(d.path()).unwrap());
        // The folder of the store index and its lock file are engine entries.
        std::fs::create_dir(d.path().join("sindex")).unwrap();
        std::fs::write(d.path().join("lock-sindex"), b"").unwrap();
        // The folder of the records of bad copies and its lock file are
        // engine entries.
        std::fs::create_dir(d.path().join("badcopy")).unwrap();
        std::fs::write(d.path().join("lock-badcopy"), b"").unwrap();
        assert!(only_engine_entries(d.path()).unwrap());
        for (entry, dir) in [("notes.txt", false), ("lock-mine", false), ("lock-pack", true), ("pack", false)] {
            let e = tempfile::tempdir().unwrap();
            if dir {
                std::fs::create_dir(e.path().join(entry)).unwrap();
            } else {
                std::fs::write(e.path().join(entry), b"").unwrap();
            }
            assert!(!only_engine_entries(e.path()).unwrap(), "{entry} dir={dir}");
        }
        assert!(only_engine_entries(&d.path().join("missing")).is_err());
    }

    /// A store has the engine spaces when it has each one but `local`,
    /// `sindex` and `badcopy`: a store of an older build has no `sindex/` and
    /// no `badcopy/`, and it stays a store.
    #[test]
    fn a_store_has_the_engine_spaces_with_or_without_the_index_and_bad_copy_folders() {
        let d = tempfile::tempdir().unwrap();
        assert!(!has_engine_spaces(d.path()));
        for dir in ["pack", "snap", "name", "lease", "gc", "branch", "moved"] {
            assert!(!has_engine_spaces(d.path()), "{dir} is missing");
            std::fs::create_dir(d.path().join(dir)).unwrap();
        }
        assert!(!has_engine_spaces(d.path()), "temp is missing");
        std::fs::create_dir(d.path().join("temp")).unwrap();
        assert!(has_engine_spaces(d.path()), "no sindex/ and no local/");
        std::fs::create_dir(d.path().join("sindex")).unwrap();
        assert!(has_engine_spaces(d.path()), "with sindex/");
        assert!(STORE_DIRS.contains(&"sindex"));
        std::fs::create_dir(d.path().join("badcopy")).unwrap();
        assert!(has_engine_spaces(d.path()), "with badcopy/");
        assert!(STORE_DIRS.contains(&"badcopy"));
    }

    #[test]
    fn a_missing_or_empty_directory_is_empty() {
        let d = tempfile::TempDir::new().unwrap();
        assert!(missing_or_empty(&d.path().join("missing")).unwrap());
        assert!(missing_or_empty(d.path()).unwrap());
        std::fs::write(d.path().join("x"), b"").unwrap();
        assert!(!missing_or_empty(d.path()).unwrap());
        assert!(missing_or_empty(&d.path().join("x")).is_err(), "a file is no directory");
    }

    /// Two paths name the same place when both resolve to one real path: a
    /// symlink and a `..` path do; a missing path is never the same.
    #[test]
    fn the_same_place_resolves_links_and_dots() {
        let d = tempfile::TempDir::new().unwrap();
        let a = d.path().join("a");
        std::fs::create_dir_all(a.join("sub")).unwrap();
        std::os::unix::fs::symlink(&a, d.path().join("link")).unwrap();
        assert!(same_place(&a, &a));
        assert!(same_place(&a, &d.path().join("link")));
        assert!(same_place(&a, &a.join("sub").join("..")));
        assert!(!same_place(&a, &a.join("sub")));
        assert!(!same_place(&a, &d.path().join("missing")));
        assert!(!same_place(&d.path().join("missing"), &d.path().join("missing")), "a missing path is not a place");
    }

    /// A real directory gives the numbers of the disk that holds it.
    #[test]
    fn a_directory_gives_the_space_of_its_disk() {
        let d = tempfile::TempDir::new().unwrap();
        let (blocks, bfree, bavail, bsize) = space(d.path()).expect("a directory has a size");
        assert!(blocks > 0 && bsize >= 512, "{blocks} blocks of {bsize}");
        assert!(bfree <= blocks && bavail <= bfree, "{bavail} <= {bfree} <= {blocks}");
    }

    /// A path that does not exist, or that is not valid UTF-8 or has a NUL
    /// byte, gives `None`.
    #[test]
    fn a_missing_or_bad_path_gives_none() {
        let d = tempfile::TempDir::new().unwrap();
        assert_eq!(space(&d.path().join("missing")), None);
        assert_eq!(space(std::path::Path::new("a\0b")), None);
    }
}
