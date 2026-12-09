//! The free space of the disk that holds a store directory: [`space`].

use std::path::Path;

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

    /// The names of the entries of `dir`, sorted.
    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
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

    /// The engine-dir check: true when each entry is a directory of the
    /// engine; false for any other entry; a missing directory is an error.
    #[test]
    fn only_the_engine_directories_pass_the_leftover_check() {
        let d = tempfile::TempDir::new().unwrap();
        assert!(only_store_dirs(d.path()).unwrap(), "an empty directory");
        for name in STORE_DIRS {
            std::fs::create_dir(d.path().join(name)).unwrap();
        }
        assert!(only_store_dirs(d.path()).unwrap(), "{:?}", entries(d.path()));
        std::fs::create_dir(d.path().join("mine")).unwrap();
        assert!(!only_store_dirs(d.path()).unwrap(), "another directory");
        let f = tempfile::TempDir::new().unwrap();
        std::fs::write(f.path().join("pack"), b"").unwrap();
        assert!(!only_store_dirs(f.path()).unwrap(), "a file with the name of an engine directory");
        assert!(only_store_dirs(&f.path().join("missing")).is_err());
        assert!(only_store_dirs(&f.path().join("pack")).is_err(), "a file is no directory");
    }

    /// The empty check: a missing and an empty directory are empty; a
    /// directory with any entry is not; a file is an error.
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
