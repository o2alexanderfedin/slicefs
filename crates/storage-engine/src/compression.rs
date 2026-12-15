//! How a writer stores new objects and the pages of new snapshot objects.
//!
//! The store format does not change with this setting: a pack entry has the
//! kind 0 (stored as it is) or 1 (one zstd frame), and a snapshot page is raw
//! or one zstd frame. Every reader reads both. The setting only decides the
//! form of what a writer writes from now on.

use std::fmt;
use std::str::FromStr;

/// The compression of new objects and of the pages of new snapshot objects.
///
/// - [`Compression::None`]: no compression. Each object is stored as it is
///   (kind 0 in the pack table), and each page of a snapshot object is raw.
/// - [`Compression::Zstd`]: zstd at a level. An object is stored as a zstd
///   frame (kind 1) only when the frame is at least 1/16 shorter than the
///   object; else it is stored as it is. Level 0 is the default level of zstd
///   (3), not "no compression". A level that zstd does not know makes each
///   write fail; [`Compression::is_valid`] tells it before.
///
/// A copy that the collector makes keeps the stored form of each object. An
/// object that is already in the store is not written again: when a write
/// finds the same object (the same id), the stored form stays as it is.
///
/// The text form ([`FromStr`], [`fmt::Display`]) is the form of
/// `--compression`: `none` (or `off`), `zstd` (level 3), `zstd:LEVEL` or
/// `LEVEL` (0-22; 0 is the default level of zstd).
///
/// ```
/// use storage_engine::Compression;
/// assert_eq!("none".parse::<Compression>(), Ok(Compression::None));
/// assert_eq!("zstd:19".parse::<Compression>(), Ok(Compression::Zstd(19)));
/// assert_eq!("0".parse::<Compression>(), Ok(Compression::Zstd(0)));
/// assert_eq!(Compression::from(6), Compression::Zstd(6));
/// assert_eq!(Compression::None.to_string(), "none");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Compression {
    /// No compression: new objects and snapshot pages are stored raw.
    None,
    /// zstd at this level (0 is the default level of zstd).
    Zstd(i32),
}

impl Compression {
    /// The zstd level of the `zstd` text form, and the default of the
    /// `slicefs` commands.
    pub const ZSTD_DEFAULT_SPEC: i32 = 3;

    /// The highest level that the text form accepts.
    pub const MAX_LEVEL: i32 = 22;

    /// The zstd level, or `None` for no compression.
    pub fn level(self) -> Option<i32> {
        match self {
            Compression::None => None,
            Compression::Zstd(level) => Some(level),
        }
    }

    /// True when a writer can use it: no compression, or a level that zstd
    /// knows.
    pub fn is_valid(self) -> bool {
        match self {
            Compression::None => true,
            Compression::Zstd(level) => zstd::compression_level_range().contains(&level),
        }
    }

    /// The stored form of `data`: a zstd frame when it is at least 1/16
    /// shorter, else `None` (store `data` as it is). Always `None` for
    /// [`Compression::None`].
    pub fn stored_form(self, data: &[u8]) -> Option<Vec<u8>> {
        match self {
            Compression::None => None,
            Compression::Zstd(level) => crate::pack::compress(data, level),
        }
    }
}

/// `Zstd(0)`: the default level of zstd. (The `slicefs` commands default to
/// `Zstd(3)`; the engine `Tuning` defaults to `Zstd(1)`.)
impl Default for Compression {
    fn default() -> Self {
        Compression::Zstd(0)
    }
}

/// A bare zstd level, as the older `zstd_level: i32` fields took it.
impl From<i32> for Compression {
    fn from(level: i32) -> Self {
        Compression::Zstd(level)
    }
}

impl fmt::Display for Compression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Compression::None => f.write_str("none"),
            Compression::Zstd(level) => write!(f, "zstd:{level}"),
        }
    }
}

impl FromStr for Compression {
    type Err = String;

    /// `none` or `off`: no compression. `zstd`: level 3. `zstd:LEVEL` or
    /// `LEVEL`: that level, 0-22 (0 is the default level of zstd).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "none" | "off" => return Ok(Compression::None),
            "zstd" => return Ok(Compression::Zstd(Self::ZSTD_DEFAULT_SPEC)),
            _ => {}
        }
        let level = s
            .strip_prefix("zstd:")
            .unwrap_or(s)
            .parse::<i32>()
            .map_err(|_| format!("unknown compression {s:?}; use none, zstd, zstd:LEVEL or LEVEL"))?;
        if (0..=Self::MAX_LEVEL).contains(&level) {
            Ok(Compression::Zstd(level))
        } else {
            Err(format!("zstd level {level} is not in 0-{} (0 is the default level of zstd)", Self::MAX_LEVEL))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_forms_parse() {
        assert_eq!("none".parse(), Ok(Compression::None));
        assert_eq!("off".parse(), Ok(Compression::None));
        assert_eq!("zstd".parse(), Ok(Compression::Zstd(3)));
        assert_eq!("zstd:0".parse(), Ok(Compression::Zstd(0)));
        assert_eq!("0".parse(), Ok(Compression::Zstd(0)));
        assert_eq!("zstd:22".parse(), Ok(Compression::Zstd(22)));
        assert_eq!("19".parse(), Ok(Compression::Zstd(19)));
        for bad in ["zstd:23", "23", "-1", "zstd:-1", "lz4", "", "zstd:", "zstd:x", "None"] {
            assert!(bad.parse::<Compression>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn display_round_trips() {
        for c in [Compression::None, Compression::Zstd(0), Compression::Zstd(3), Compression::Zstd(22)] {
            assert_eq!(c.to_string().parse(), Ok(c));
        }
    }

    #[test]
    fn none_never_compresses() {
        let text = b"compressible text ".repeat(1000);
        assert_eq!(Compression::None.stored_form(&text), None);
        assert!(Compression::Zstd(0).stored_form(&text).is_some());
        assert_eq!((Compression::None.level(), Compression::Zstd(5).level()), (None, Some(5)));
        assert!(Compression::None.is_valid() && Compression::Zstd(0).is_valid());
        assert!(!Compression::Zstd(100_000).is_valid());
        assert_eq!(Compression::from(7), Compression::Zstd(7));
        assert_eq!(Compression::default(), Compression::Zstd(0));
    }
}
