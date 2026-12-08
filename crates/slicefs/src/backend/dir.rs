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
    use super::space;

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
