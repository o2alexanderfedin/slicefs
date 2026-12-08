//! The free space of the disk that holds a store directory: [`space`].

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
