//! The comparison surface names no design.

const WORDS: [&str; 13] = [
    "path",
    "mmap",
    "flock",
    "rename",
    "pack",
    "segment",
    "blob",
    "etag",
    "multipart",
    "punch",
    "lease",
    "is_live",
    "log_gen",
];

/// The first bad word in the code, with its line.
fn find(code: &str) -> Option<String> {
    code.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .find_map(|l| {
            let low = l.to_lowercase();
            WORDS
                .iter()
                .find(|w| low.contains(**w))
                .map(|w| format!("{w}: {l}"))
        })
}

#[test]
fn session_names_no_design() {
    assert_eq!(find(include_str!("../src/session.rs")), None);
}

#[test]
fn the_word_check_can_fail() {
    for w in WORDS {
        assert!(find(&format!("    fn do_{w}s(&self);")).is_some(), "{w}");
        assert!(find(&format!("    /// {w}")).is_none(), "{w}");
    }
    assert!(find("struct PackFile;").is_some());
}
