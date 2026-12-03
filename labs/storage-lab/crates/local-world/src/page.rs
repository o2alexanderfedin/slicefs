//! Pages of names in order. A directory has no order, so each page (or each
//! window) is one read of the directory that keeps only the smallest names.

use lab_facade::Page;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

/// The most items of a page.
pub(crate) const LIST_PAGE: usize = 1000;

/// The first `cap` items of a directory, and true when there are more. `item`
/// gives `None` for a file that does not count.
pub(crate) fn smallest<T: Ord>(
    dir: &Path,
    cap: usize,
    mut item: impl FnMut(&Path) -> io::Result<Option<T>>,
) -> io::Result<(BTreeSet<T>, bool)> {
    let mut set = BTreeSet::new();
    let mut more = false;
    for e in fs::read_dir(dir)? {
        if let Some(t) = item(&e?.path())? {
            set.insert(t);
        }
        if set.len() > cap {
            set.pop_last();
            more = true;
        }
    }
    Ok((set, more))
}

/// Where a page starts: the name, and true when the name itself is left out.
pub(crate) type Start = (String, bool);

/// The start of a page with a prefix after a token.
pub(crate) fn start(prefix: &str, after: Option<&[u8]>) -> Start {
    match after.map(String::from_utf8_lossy) {
        Some(t) if t.as_ref() >= prefix => (t.into_owned(), true),
        _ => (prefix.to_string(), false),
    }
}

/// True when the name comes at or after the start.
pub(crate) fn from(start: &Start, name: &str) -> bool {
    name > start.0.as_str() || (name == start.0 && !start.1)
}

/// A page whose token is its last item.
pub(crate) fn page<T>(items: Vec<T>, more: bool, token: impl Fn(&T) -> String) -> Page<T> {
    let last = items.last().filter(|_| more);
    let next = last.map(|t| token(t).into_bytes());
    Page { items, next }
}
