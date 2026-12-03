//! Keys as file names.
//!
//! A name is `k` and the key. `a-z`, `0-9`, `-`, `_` and `.` stay; every other
//! byte is `%` and two lower-case hex digits. So no name is `.` or `..`, none
//! has a `/` or a NUL, and two keys never have the same name, also on a file
//! system that folds case or Unicode forms.
//!
//! A key whose name is too long for a file system gets the name `h` and the
//! BLAKE3 digest of the key. Such a file holds its key inside.

use lab_facade::ObjId;
use std::path::Path;

/// The longest key in bytes, as on S3.
pub(crate) const MAX_KEY: usize = 1024;
/// The longest file name of all usual file systems.
const MAX_NAME: usize = 255;

/// The name of a key when it is short enough.
pub(crate) fn plain_name(key: &str) -> Option<String> {
    let mut s = String::from("k");
    for b in key.bytes() {
        match b {
            b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => s.push(b as char),
            _ => s.push_str(&format!("%{b:02x}")),
        }
        if s.len() > MAX_NAME {
            return None;
        }
    }
    Some(s)
}

/// The name of a key, or `None` when the key is too long.
pub(crate) fn file_name(key: &str) -> Option<String> {
    if key.len() > MAX_KEY {
        return None;
    }
    Some(plain_name(key).unwrap_or_else(|| format!("h{}", ObjId::of(key.as_bytes()))))
}

/// The key of a name that [`plain_name`] made.
pub(crate) fn key_of(name: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut rest = name.strip_prefix('k')?.as_bytes();
    while let Some((b, tail)) = rest.split_first() {
        rest = tail;
        if *b == b'%' {
            let (hex, tail) = rest.split_at_checked(2)?;
            out.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            rest = tail;
        } else {
            out.push(*b);
        }
    }
    let key = String::from_utf8(out).ok()?;
    // Only the one right form counts.
    (plain_name(&key).as_deref() == Some(name)).then_some(key)
}

/// The last part of a path as text. Our own names are always text.
pub(crate) fn last(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn hostile_keys_are_safe_names_and_come_back() {
        let long = "x".repeat(254);
        let keys = [
            "", ".", "..", "../x", "/etc/x", "a/b", "a\\b", "a\0b", "a", "A", "%41", "k", "\u{ff}",
            "\u{fe}", "e\u{301}", "\u{e9}", "con", "a\n", "o/1eff", "...", &long,
        ];
        let mut seen = BTreeSet::new();
        for k in keys {
            let n = file_name(k).unwrap();
            assert!(n.len() <= MAX_NAME && n.starts_with('k'), "{n}");
            let safe = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.%".contains(&b);
            assert!(n.bytes().all(safe), "{n}");
            assert_eq!(key_of(&n).as_deref(), Some(k));
            assert!(seen.insert(n));
        }
    }

    #[test]
    fn each_char_is_one_name() {
        let chars: Vec<char> = (0..=0x10ff).filter_map(char::from_u32).collect();
        let names: BTreeSet<_> = chars
            .iter()
            .map(|c| file_name(&c.to_string()).unwrap().to_lowercase())
            .collect();
        assert_eq!(names.len(), chars.len());
    }

    #[test]
    fn long_keys_get_a_digest_and_too_long_ones_nothing() {
        let a = file_name(&"x".repeat(255)).unwrap();
        let b = file_name(&"x".repeat(MAX_KEY)).unwrap();
        assert!(a.starts_with('h') && b.starts_with('h') && a != b);
        assert!(file_name(&"/".repeat(85)).unwrap().starts_with('h'));
        assert_eq!(file_name(&"x".repeat(MAX_KEY + 1)), None);
    }

    #[test]
    fn foreign_names_are_no_keys() {
        for n in [
            ".DS_Store",
            "x",
            "k%4",
            "k%zz",
            "k%41%",
            "kA",
            "k%61",
            "k%FF",
            "k%ff",
            "k%+1",
        ] {
            assert_eq!(key_of(n), None, "{n}");
        }
    }
}
