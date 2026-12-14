//! The tar import scanner (OBJ-07, plan 49-12; D-5 of Phase 49).
//!
//! The scanner reads a ustar, GNU or pax archive block by block from a
//! [`Read`]. It gives one [`ScanEvent::Member`] per member and one
//! [`ScanEvent::End`] at the end. It never seeks and never holds file data:
//! the caller reads the data of a member through [`Scanner::data_reader`], or
//! the scanner skips it.
//!
//! Every byte of the input is untrusted. Each header is checked: the
//! checksum, each number (octal or base-256, with overflow checks), the magic
//! and the type flag. A bad header stops the scan with an error that holds
//! the byte offset of the header.
//!
//! # Spans
//!
//! A span is a half-open byte range `(start, end)` of the input. The spans of
//! one scan cover the input from byte 0 to its end, with no gap and no
//! overlap, except the NUL padding after the data of a member:
//!
//! - `header_span` of a member starts where the last member (with its
//!   padding) ends. It holds all header blocks of the member: pax `g` and `x`
//!   headers, GNU `L` and `K` records, a GNU `V` volume label, each with its
//!   data and padding, then the ustar header block.
//! - `data_span` starts at the end of `header_span` and holds exactly the
//!   data bytes. The padding to the next 512-byte boundary follows it.
//! - `end_span` starts where the last member ends. It holds any `g` or `V`
//!   headers after the last member, then the two zero blocks.
//! - `trailer_span` holds all bytes after the two zero blocks, to the end of
//!   the input (often zero padding to a 10,240-byte record). The import view
//!   keeps them (D-5).
//!
//! # Bounded RAM
//!
//! The scanner holds one header block and the metadata of the member it reads:
//! the pax records of `x` and `g` headers and the GNU long name and link. The
//! sum of these is at most [`MAX_META`] (1 MiB). The size of each such record
//! is checked before it is read, so a larger one fails with
//! [`ScanError::TooBig`] before the bytes come into RAM. The path and the
//! link target of an event are copies for the caller, outside this limit: for
//! a short time, RAM can hold the records and these copies.
//!
//! # Rules
//!
//! - pax `x` records apply to the next member; pax `g` records apply to all
//!   later members, until a later `g` record with the same key (POSIX). An
//!   empty value of a used key is refused: POSIX reads it as "remove the
//!   value", GNU tar 1.34 as an error.
//! - The pax keys `path`, `linkpath`, `size`, `uid`, `gid` and `mtime` are
//!   used (`mtime` in whole seconds, the floor of its value). `uname`,
//!   `gname`, `hdrcharset` and unknown keys are read and dropped. Names are
//!   bytes: `hdrcharset=BINARY`
//!   (Q-49-1) needs no change of them.
//! - The path of a member: a pax `path`, else a GNU `L` record, else the
//!   ustar `prefix` and `name` (the prefix only with the POSIX magic). The link
//!   target: a pax `linkpath`, else a GNU `K` record, else `linkname`.
//! - Refused: sparse members (GNU type `S`, pax `GNU.sparse.*` keys),
//!   multi-volume members (GNU type `M`, pax `GNU.volume.offset`, `.size`
//!   and `.filename`), unknown type flags, and data on a member that is not a
//!   file (GNU tar and libarchive do not agree how to read it).
//! - The end of the archive is two zero blocks. A stream that ends before
//!   them, also after one zero block, is an error: a cut stream cannot be
//!   told apart from a whole one.
//!
//! The paths stay as the archive has them. [`normalize_path`] applies the
//! path rules of D-5 for the import of plan 49-18.

use std::io::{self, ErrorKind, Read};
use std::ops::Range;

use super::canon::{BLOCK, EntryKind, TarEntry, padding};

/// The most bytes of member metadata the scanner holds at one time: pax
/// records, GNU long names and links (1 MiB).
pub const MAX_META: usize = 1 << 20;

/// A half-open byte range `(start, end)` of the input.
pub type Span = (u64, u64);

/// One event of a scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanEvent {
    /// One member of the archive. The path and link target are the bytes of
    /// the archive after pax and GNU long records; `mode` holds only
    /// `mode & 0o7777`.
    Member {
        /// The resolved entry.
        entry: TarEntry,
        /// The header blocks of the member (see the module docs).
        header_span: Span,
        /// The data bytes of the member, with no padding.
        data_span: Span,
    },
    /// The end of the archive.
    End {
        /// Any `g` or `V` headers after the last member, then the two zero
        /// blocks.
        end_span: Span,
        /// The bytes after the two zero blocks, to the end of the input.
        trailer_span: Span,
    },
}

/// An error of the scan. Each kind holds the byte offset of the header that
/// is bad, or of the place where the input is bad.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    /// The input failed.
    #[error("tar input read error at byte {offset}: {source}")]
    Io {
        /// The position of the read.
        offset: u64,
        /// The error of the input.
        #[source]
        source: io::Error,
    },
    /// The input ends inside the header block, the records or the data of
    /// the member whose header starts at `offset`.
    #[error("the tar input ends inside the member whose header starts at byte {offset}")]
    Truncated {
        /// The start of the cut header.
        offset: u64,
    },
    /// The input ends at `offset`, a block boundary, with no two zero blocks.
    #[error("the tar input ends at byte {offset} with no end blocks")]
    MissingEnd {
        /// The end of the input.
        offset: u64,
    },
    /// A zero block that a second zero block does not follow.
    #[error("the zero block at byte {offset} is not followed by a second zero block")]
    LoneZeroBlock {
        /// The start of the zero block.
        offset: u64,
    },
    /// The checksum of a header block is wrong.
    #[error("bad tar header checksum at byte {offset}")]
    BadChecksum {
        /// The start of the header block.
        offset: u64,
    },
    /// The magic of a header block is not ustar or GNU.
    #[error("the block at byte {offset} is not a ustar or GNU tar header")]
    BadMagic {
        /// The start of the header block.
        offset: u64,
    },
    /// A number field or a pax number value is bad or does not fit.
    #[error("bad {field} value in the tar header at byte {offset}")]
    BadNumber {
        /// The start of the header block.
        offset: u64,
        /// The name of the field or pax key.
        field: &'static str,
    },
    /// The records of a pax header are bad.
    #[error("bad pax records in the tar header at byte {offset}: {reason}")]
    BadPax {
        /// The start of the pax header block.
        offset: u64,
        /// What is wrong.
        reason: &'static str,
    },
    /// Pax records or a GNU long name or link of more than [`MAX_META`]
    /// bytes, alone or with the metadata held before them.
    #[error("the {what} at byte {offset} has {size} bytes; the limit of metadata is 1 MiB")]
    TooBig {
        /// The start of the header block.
        offset: u64,
        /// The kind of record.
        what: &'static str,
        /// The size in the header.
        size: u64,
    },
    /// A member type or a feature that the scanner refuses.
    #[error("the tar member at byte {offset} is not supported: {what} (type flag {typeflag:?})")]
    Unsupported {
        /// The start of the header block.
        offset: u64,
        /// What is not supported.
        what: &'static str,
        /// The type flag byte of the header.
        typeflag: char,
    },
    /// A pax `x` header or a GNU `L` or `K` record with no member after it,
    /// or two of one kind for one member.
    #[error("the tar header at byte {offset} has no member of its own after it")]
    Orphan {
        /// The start of the header block.
        offset: u64,
    },
    /// The scan failed before; it does not go on.
    #[error("the tar scan failed before; it cannot go on")]
    Failed,
}

impl ScanError {
    /// The byte offset in the error, if it has one.
    pub fn offset(&self) -> Option<u64> {
        match self {
            ScanError::Io { offset, .. }
            | ScanError::Truncated { offset }
            | ScanError::MissingEnd { offset }
            | ScanError::LoneZeroBlock { offset }
            | ScanError::BadChecksum { offset }
            | ScanError::BadMagic { offset }
            | ScanError::BadNumber { offset, .. }
            | ScanError::BadPax { offset, .. }
            | ScanError::TooBig { offset, .. }
            | ScanError::Unsupported { offset, .. }
            | ScanError::Orphan { offset } => Some(*offset),
            ScanError::Failed => None,
        }
    }
}

/// An error of [`normalize_path`] (D-5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    /// The path starts with `/`.
    #[error("the tar path is absolute")]
    Absolute,
    /// The path has a `..` part.
    #[error("the tar path has a '..' part")]
    DotDot,
    /// The path holds a NUL byte.
    #[error("the tar path holds a NUL byte")]
    Nul,
}

/// The path rules of D-5 for an import: an absolute path, a path with a `..`
/// part or a NUL byte fails; `.` parts, repeated `/` and a `/` at the end are
/// removed. `.` and `./` give the root: an empty path.
pub fn normalize_path(path: &[u8]) -> Result<Vec<u8>, PathError> {
    if path.contains(&0) {
        return Err(PathError::Nul);
    }
    if path.first() == Some(&b'/') {
        return Err(PathError::Absolute);
    }
    let mut out = Vec::with_capacity(path.len());
    for part in path.split(|&b| b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => return Err(PathError::DotDot),
            _ => {
                if !out.is_empty() {
                    out.push(b'/');
                }
                out.extend_from_slice(part);
            }
        }
    }
    Ok(out)
}

/// The values of one pax header that the scanner uses. `path` and `linkpath`
/// are ranges in `raw`, so the records are held once.
#[derive(Default)]
struct Pax {
    raw: Vec<u8>,
    path: Option<Range<usize>>,
    linkpath: Option<Range<usize>>,
    size: Option<u64>,
    uid: Option<u64>,
    gid: Option<u64>,
    mtime: Option<i64>,
}

impl Pax {
    fn path(&self) -> Option<&[u8]> {
        self.path.as_ref().map(|r| &self.raw[r.clone()])
    }

    fn linkpath(&self) -> Option<&[u8]> {
        self.linkpath.as_ref().map(|r| &self.raw[r.clone()])
    }
}

/// The parsed fields of one ustar or GNU header block.
struct Header {
    path: Vec<u8>,
    mode: u32,
    uid: u64,
    gid: u64,
    size: u64,
    mtime: i64,
    typeflag: u8,
    linkname: Vec<u8>,
    devmajor: u32,
    devminor: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Members,
    Done,
    Failed,
}

/// A streaming scanner of a tar archive (see the module docs).
pub struct Scanner<R: Read> {
    r: R,
    /// The bytes read from `r`.
    pos: u64,
    block: [u8; BLOCK],
    state: State,
    /// The data bytes of the last member that are not read yet, and the
    /// padding after them.
    data_left: u64,
    pad_left: u64,
    /// The start of the ustar header of the last member.
    member_at: u64,
    /// The values of the pax `g` headers so far (the raw bytes of the last
    /// `g` header that set a path or link path are held).
    global: Pax,
    /// The most bytes of metadata held at one time, with the header block.
    peak: usize,
}

impl<R: Read> Scanner<R> {
    /// A scanner of the archive that `r` gives, from its first byte.
    pub fn new(r: R) -> Self {
        Scanner {
            r,
            pos: 0,
            block: [0; BLOCK],
            state: State::Members,
            data_left: 0,
            pad_left: 0,
            member_at: 0,
            global: Pax::default(),
            peak: BLOCK,
        }
    }

    /// The most bytes the scanner held at one time: the header block and the
    /// metadata of pax records and GNU long records. It is at most
    /// [`MAX_META`] plus one block.
    pub fn peak_held(&self) -> usize {
        self.peak
    }

    /// The input reader. A read from it moves the input past the scanner:
    /// only a reader that passes each byte on (a tee) may be changed here.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.r
    }

    /// The next event; `None` after [`ScanEvent::End`]. The data of the last
    /// member that the caller did not read is skipped first. After an error,
    /// each call gives [`ScanError::Failed`].
    pub fn next_event(&mut self) -> Result<Option<ScanEvent>, ScanError> {
        match self.state {
            State::Done => return Ok(None),
            State::Failed => return Err(ScanError::Failed),
            State::Members => {}
        }
        let out = self.step();
        match &out {
            Err(_) => self.state = State::Failed,
            Ok(Some(ScanEvent::End { .. })) => self.state = State::Done,
            Ok(_) => {}
        }
        out
    }

    /// A reader of the data of the last member. It gives at most the bytes of
    /// its data span; an input that ends before them is an
    /// [`ErrorKind::UnexpectedEof`] error (and the next event is
    /// [`ScanError::Truncated`]).
    pub fn data_reader(&mut self) -> DataReader<'_, R> {
        DataReader { s: self }
    }

    fn step(&mut self) -> Result<Option<ScanEvent>, ScanError> {
        let left = self.data_left + self.pad_left;
        self.skip(left, self.member_at)?;
        self.data_left = 0;
        self.pad_left = 0;

        let start = self.pos;
        let mut x: Option<(u64, Pax)> = None;
        let mut long_name: Option<(u64, Vec<u8>)> = None;
        let mut long_link: Option<(u64, Vec<u8>)> = None;
        loop {
            let at = self.pos;
            if !self.read_block(at)? {
                return Err(ScanError::MissingEnd { offset: at });
            }
            if self.block.iter().all(|&b| b == 0) {
                if let Some(first) = [x.as_ref().map(|v| v.0), long_name.as_ref().map(|v| v.0), long_link.as_ref().map(|v| v.0)]
                    .into_iter()
                    .flatten()
                    .min()
                {
                    return Err(ScanError::Orphan { offset: first });
                }
                return self.end(start, at).map(Some);
            }
            let h = parse_header(&self.block, at)?;
            let held = x.as_ref().map_or(0, |v| v.1.raw.len())
                + long_name.as_ref().map_or(0, |v| v.1.len())
                + long_link.as_ref().map_or(0, |v| v.1.len());
            match h.typeflag {
                b'x' => {
                    if let Some((first, _)) = x {
                        return Err(ScanError::Orphan { offset: first });
                    }
                    let raw = self.read_meta(h.size, at, held, "pax header")?;
                    x = Some((at, parse_pax(raw, at)?));
                }
                b'g' => {
                    let raw = self.read_meta(h.size, at, held, "pax global header")?;
                    let g = parse_pax(raw, at)?;
                    self.merge_global(g, at)?;
                }
                b'L' | b'K' => {
                    let slot = if h.typeflag == b'L' { &long_name } else { &long_link };
                    if let Some((first, _)) = slot {
                        return Err(ScanError::Orphan { offset: *first });
                    }
                    let what = if h.typeflag == b'L' { "GNU long name" } else { "GNU long link" };
                    let mut v = self.read_meta(h.size, at, held, what)?;
                    // The record ends with a NUL; the name is the bytes before it.
                    if let Some(n) = v.iter().position(|&b| b == 0) {
                        v.truncate(n);
                    }
                    if h.typeflag == b'L' {
                        long_name = Some((at, v));
                    } else {
                        long_link = Some((at, v));
                    }
                }
                b'V' => {
                    // A GNU volume label: no tree entry; its bytes stay in the span.
                    let n = h.size.checked_add(padding(h.size) as u64);
                    self.skip(n.ok_or(ScanError::BadNumber { offset: at, field: "size" })?, at)?;
                }
                b'0' | 0 | b'7' | b'1'..=b'6' => {
                    let x = x.map(|v| v.1);
                    let entry = self.entry(h, x.as_ref(), long_name.map(|v| v.1), long_link.map(|v| v.1), at)?;
                    let size = match entry.kind {
                        EntryKind::File { size } => size,
                        _ => 0,
                    };
                    let data_start = self.pos;
                    // The data and its padding must fit in a u64 offset.
                    data_start
                        .checked_add(size)
                        .and_then(|e| e.checked_add(padding(size) as u64))
                        .ok_or(ScanError::BadNumber { offset: at, field: "size" })?;
                    self.member_at = at;
                    self.data_left = size;
                    self.pad_left = padding(size) as u64;
                    return Ok(Some(ScanEvent::Member {
                        entry,
                        header_span: (start, data_start),
                        data_span: (data_start, data_start + size),
                    }));
                }
                _ => return Err(unsupported(at, "unknown type flag", h.typeflag)),
            }
        }
    }

    /// The entry of the member with header `h` and the pax and GNU long records
    /// before it.
    fn entry(
        &self,
        h: Header,
        x: Option<&Pax>,
        long_name: Option<Vec<u8>>,
        long_link: Option<Vec<u8>>,
        at: u64,
    ) -> Result<TarEntry, ScanError> {
        let g = &self.global;
        // A number: the `x` value, else the `g` value, else the header.
        let size = x.and_then(|p| p.size).or(g.size).unwrap_or(h.size);
        let uid = x.and_then(|p| p.uid).or(g.uid).unwrap_or(h.uid);
        let gid = x.and_then(|p| p.gid).or(g.gid).unwrap_or(h.gid);
        let mtime = x.and_then(|p| p.mtime).or(g.mtime).unwrap_or(h.mtime);

        // The path: pax `x`, else GNU `L`, else pax `g`, else the header.
        let path = match (x.and_then(Pax::path), long_name, g.path()) {
            (Some(p), _, _) => p.to_vec(),
            (None, Some(l), _) => l,
            (None, None, Some(p)) => p.to_vec(),
            (None, None, None) => h.path,
        };
        let target = match (x.and_then(Pax::linkpath), long_link, g.linkpath()) {
            (Some(p), _, _) => p.to_vec(),
            (None, Some(l), _) => l,
            (None, None, Some(p)) => p.to_vec(),
            (None, None, None) => h.linkname,
        };

        let kind = match h.typeflag {
            // An old header (type NUL) with a `/` at the end of its path is a directory.
            0 if path.ends_with(b"/") => EntryKind::Dir,
            b'0' | 0 | b'7' => EntryKind::File { size },
            b'1' => EntryKind::HardLink { target },
            b'2' => EntryKind::Symlink { target },
            b'3' => EntryKind::Char { major: h.devmajor, minor: h.devminor },
            b'4' => EntryKind::Block { major: h.devmajor, minor: h.devminor },
            b'5' => EntryKind::Dir,
            _ => EntryKind::Fifo,
        };
        if size != 0 && !matches!(kind, EntryKind::File { .. }) {
            return Err(unsupported(at, "data on a member that is not a file", h.typeflag));
        }
        Ok(TarEntry { path, kind, mode: h.mode, uid, gid, mtime })
    }

    /// Adds the values of a `g` header to the global values: a key in `g`
    /// replaces the old value of that key (POSIX). Only a path and a link
    /// path stay as bytes, copied into one new buffer.
    fn merge_global(&mut self, g: Pax, at: u64) -> Result<(), ScanError> {
        let old = std::mem::take(&mut self.global);
        let path = g.path().or(old.path());
        let linkpath = g.linkpath().or(old.linkpath());
        let copy = path.map_or(0, <[u8]>::len) + linkpath.map_or(0, <[u8]>::len);
        let held = g.raw.len() + old.raw.len() + copy;
        if held > MAX_META {
            return Err(ScanError::TooBig { offset: at, what: "pax global header", size: g.raw.len() as u64 });
        }
        self.peak = self.peak.max(BLOCK + held);
        let mut merged = Pax {
            raw: Vec::with_capacity(copy),
            path: None,
            linkpath: None,
            size: g.size.or(old.size),
            uid: g.uid.or(old.uid),
            gid: g.gid.or(old.gid),
            mtime: g.mtime.or(old.mtime),
        };
        if let Some(p) = path {
            merged.raw.extend_from_slice(p);
            merged.path = Some(0..p.len());
        }
        if let Some(p) = linkpath {
            let s = merged.raw.len();
            merged.raw.extend_from_slice(p);
            merged.linkpath = Some(s..merged.raw.len());
        }
        self.global = merged;
        Ok(())
    }

    /// Reads the two zero blocks (the first is in `self.block`, at `at`) and
    /// the trailer to the end of the input.
    fn end(&mut self, start: u64, at: u64) -> Result<ScanEvent, ScanError> {
        let second = self.pos;
        if !self.read_block(second)? {
            return Err(ScanError::MissingEnd { offset: second });
        }
        if self.block.iter().any(|&b| b != 0) {
            return Err(ScanError::LoneZeroBlock { offset: at });
        }
        let end = self.pos;
        let n = io::copy(&mut self.r, &mut io::sink()).map_err(|e| ScanError::Io { offset: end, source: e })?;
        self.pos = end + n;
        Ok(ScanEvent::End { end_span: (start, end), trailer_span: (end, self.pos) })
    }

    /// Reads the records of a pax or GNU long header of `size` bytes and skips
    /// the padding after them. `held` is the metadata of this member held
    /// now; the global values are held too.
    fn read_meta(&mut self, size: u64, at: u64, held: usize, what: &'static str) -> Result<Vec<u8>, ScanError> {
        let total = (held + self.global.raw.len()) as u64;
        let too_big = ScanError::TooBig { offset: at, what, size };
        if size > MAX_META as u64 || total + size > MAX_META as u64 {
            return Err(too_big);
        }
        let n = size as usize;
        self.peak = self.peak.max(BLOCK + total as usize + n);
        let mut v = vec![0u8; n];
        match self.r.read_exact(&mut v) {
            Ok(()) => self.pos += size,
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Err(ScanError::Truncated { offset: at }),
            Err(e) => return Err(ScanError::Io { offset: self.pos, source: e }),
        }
        self.skip(padding(size) as u64, at)?;
        Ok(v)
    }

    /// Reads one block into `self.block`: `false` when the input ends before
    /// its first byte; an error when it ends inside it.
    fn read_block(&mut self, at: u64) -> Result<bool, ScanError> {
        let mut got = 0;
        while got < BLOCK {
            match self.r.read(&mut self.block[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(ScanError::Io { offset: self.pos + got as u64, source: e }),
            }
        }
        self.pos += got as u64;
        match got {
            0 => Ok(false),
            BLOCK => Ok(true),
            _ => Err(ScanError::Truncated { offset: at }),
        }
    }

    /// Reads and drops `n` bytes; an input that ends before them is an error
    /// of the member whose header starts at `at`.
    fn skip(&mut self, n: u64, at: u64) -> Result<(), ScanError> {
        if n == 0 {
            return Ok(());
        }
        let got = io::copy(&mut (&mut self.r).take(n), &mut io::sink())
            .map_err(|e| ScanError::Io { offset: self.pos, source: e })?;
        self.pos += got;
        if got < n {
            return Err(ScanError::Truncated { offset: at });
        }
        Ok(())
    }
}

/// A reader of the data of one member (see [`Scanner::data_reader`]).
pub struct DataReader<'a, R: Read> {
    s: &'a mut Scanner<R>,
}

impl<R: Read> Read for DataReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let s = &mut *self.s;
        if s.data_left == 0 || buf.is_empty() {
            return Ok(0);
        }
        let want = buf.len().min(usize::try_from(s.data_left).unwrap_or(usize::MAX));
        let n = s.r.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "the tar input ends inside the data of a member"));
        }
        s.data_left -= n as u64;
        s.pos += n as u64;
        Ok(n)
    }
}

fn unsupported(offset: u64, what: &'static str, typeflag: u8) -> ScanError {
    ScanError::Unsupported { offset, what, typeflag: char::from(typeflag) }
}

/// The bytes of a NUL-ended field (all of it when it has no NUL).
fn cstr(field: &[u8]) -> &[u8] {
    match field.iter().position(|&b| b == 0) {
        Some(n) => &field[..n],
        None => field,
    }
}

/// Parses one ustar or GNU header block that is not all zero.
fn parse_header(b: &[u8; BLOCK], at: u64) -> Result<Header, ScanError> {
    // The checksum: the sum of the bytes with the checksum field read as 8
    // spaces. Most tars sum unsigned bytes; some old ones sum signed bytes.
    let want = number(&b[148..156]).ok_or(ScanError::BadChecksum { offset: at })?;
    let (mut unsigned, mut signed) = (0i128, 0i128);
    for (i, &c) in b.iter().enumerate() {
        let c = if (148..156).contains(&i) { b' ' } else { c };
        unsigned += i128::from(c);
        signed += i128::from(c as i8);
    }
    if want != unsigned && want != signed {
        return Err(ScanError::BadChecksum { offset: at });
    }

    // Refused types first: GNU tar writes an `M` header with no magic.
    match b[156] {
        b'S' => return Err(unsupported(at, "sparse member (GNU type S)", b'S')),
        b'M' => return Err(unsupported(at, "multi-volume member (GNU type M)", b'M')),
        _ => {}
    }
    let posix = &b[257..263] == b"ustar\0";
    if !posix && &b[257..263] != b"ustar " {
        return Err(ScanError::BadMagic { offset: at });
    }
    let name = cstr(&b[0..100]);
    let prefix = if posix { cstr(&b[345..500]) } else { b"" };
    let mut path = Vec::with_capacity(prefix.len() + 1 + name.len());
    if !prefix.is_empty() {
        path.extend_from_slice(prefix);
        path.push(b'/');
    }
    path.extend_from_slice(name);

    let typeflag = b[156];
    let field = |r: Range<usize>, name: &'static str| number(&b[r]).ok_or(ScanError::BadNumber { offset: at, field: name });
    let unsigned_field = |r: Range<usize>, name: &'static str| {
        u64::try_from(field(r, name)?).map_err(|_| ScanError::BadNumber { offset: at, field: name })
    };
    let mode = unsigned_field(100..108, "mode")?;
    let uid = unsigned_field(108..116, "uid")?;
    let gid = unsigned_field(116..124, "gid")?;
    let size = unsigned_field(124..136, "size")?;
    let mtime = i64::try_from(field(136..148, "mtime")?).map_err(|_| ScanError::BadNumber { offset: at, field: "mtime" })?;
    let (mut devmajor, mut devminor) = (0, 0);
    if matches!(typeflag, b'3' | b'4') {
        let dev = |r, name| {
            u32::try_from(unsigned_field(r, name)?).map_err(|_| ScanError::BadNumber { offset: at, field: name })
        };
        devmajor = dev(329..337, "devmajor")?;
        devminor = dev(337..345, "devminor")?;
    }
    Ok(Header {
        path,
        mode: (mode & 0o7777) as u32,
        uid,
        gid,
        size,
        mtime,
        typeflag,
        linkname: cstr(&b[157..257]).to_vec(),
        devmajor,
        devminor,
    })
}

/// A number field: octal digits (leading spaces; then NUL or space bytes to
/// the end; all NUL is 0), or base-256 when the first byte has its 0x80 bit
/// (GNU: the 0x40 bit is the sign, two's complement). `None` when the field
/// is bad.
fn number(f: &[u8]) -> Option<i128> {
    if f.is_empty() {
        return None;
    }
    if f[0] & 0x80 != 0 {
        // At most 12 bytes: 94 bits of value, which fit in i128.
        if f.len() > 12 {
            return None;
        }
        let mut v = i128::from(f[0] & 0x3f);
        for &c in &f[1..] {
            v = (v << 8) | i128::from(c);
        }
        if f[0] & 0x40 != 0 {
            v -= 1i128 << (8 * f.len() - 2);
        }
        return Some(v);
    }
    let mut i = 0;
    while i < f.len() && f[i] == b' ' {
        i += 1;
    }
    let mut v: i128 = 0;
    while i < f.len() && (b'0'..=b'7').contains(&f[i]) {
        v = v * 8 + i128::from(f[i] - b'0');
        i += 1;
    }
    if f[i..].iter().all(|&c| c == 0 || c == b' ') { Some(v) } else { None }
}

/// Parses the records of a pax header: `"<len> <key>=<value>\n"` each.
fn parse_pax(raw: Vec<u8>, at: u64) -> Result<Pax, ScanError> {
    let bad = |reason| ScanError::BadPax { offset: at, reason };
    let mut p = Pax::default();
    let mut i = 0;
    while i < raw.len() {
        let rest = &raw[i..];
        // NUL bytes after the last record.
        if rest.iter().all(|&b| b == 0) {
            break;
        }
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 8 || rest.get(digits) != Some(&b' ') {
            return Err(bad("a record does not start with its length"));
        }
        let len: usize = std::str::from_utf8(&rest[..digits]).ok().and_then(|s| s.parse().ok()).ok_or(bad("bad record length"))?;
        // "<len> k=\n" is the shortest record.
        if len < digits + 4 || len > rest.len() {
            return Err(bad("a record length does not fit"));
        }
        if rest[len - 1] != b'\n' {
            return Err(bad("a record does not end with a newline"));
        }
        let body = digits + 1..len - 1;
        let eq = rest[body.clone()].iter().position(|&b| b == b'=').ok_or(bad("a record has no '='"))?;
        if eq == 0 {
            return Err(bad("a record has an empty key"));
        }
        let key = &rest[body.start..body.start + eq];
        let value = i + body.start + eq + 1..i + body.end;
        let v = &raw[value.clone()];
        let used = matches!(key, b"path" | b"linkpath" | b"size" | b"uid" | b"gid" | b"mtime");
        if used && v.is_empty() {
            return Err(bad("an empty value of a used key"));
        }
        let num = |field, n: Option<u64>| n.ok_or(ScanError::BadNumber { offset: at, field });
        match key {
            b"path" => p.path = Some(value),
            b"linkpath" => p.linkpath = Some(value),
            b"size" => p.size = Some(num("size", decimal(v))?),
            b"uid" => p.uid = Some(num("uid", decimal(v))?),
            b"gid" => p.gid = Some(num("gid", decimal(v))?),
            b"mtime" => p.mtime = Some(seconds(v).ok_or(ScanError::BadNumber { offset: at, field: "mtime" })?),
            k if k.starts_with(b"GNU.sparse.") => {
                return Err(unsupported(at, "sparse member (GNU.sparse pax keys)", b'x'));
            }
            b"GNU.volume.offset" | b"GNU.volume.size" | b"GNU.volume.filename" => {
                return Err(unsupported(at, "multi-volume member (GNU.volume pax keys)", b'x'));
            }
            // uname, gname, hdrcharset and unknown keys: read and dropped.
            _ => {}
        }
        i += len;
    }
    p.raw = raw;
    Ok(p)
}

/// A decimal u64 with no sign: `None` when bad or too big.
fn decimal(v: &[u8]) -> Option<u64> {
    if v.is_empty() || !v.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(v).ok()?.parse().ok()
}

/// A pax time: an optional `-`, decimal seconds, an optional fraction. The
/// result is the whole seconds at or before the time (the floor), as the
/// `tv_sec` that GNU tar makes: `-1.5` gives -2, `1.5` gives 1.
fn seconds(v: &[u8]) -> Option<i64> {
    let (neg, digits) = match v.strip_prefix(b"-") {
        Some(d) => (true, d),
        None => (false, v),
    };
    let (whole, fraction) = match digits.iter().position(|&b| b == b'.') {
        Some(n) => (&digits[..n], &digits[n + 1..]),
        None => (digits, &b""[..]),
    };
    if !fraction.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let s = i64::try_from(decimal(whole)?).ok()?;
    let below = neg && fraction.iter().any(|&b| b != b'0');
    Some(if neg { -s - i64::from(below) } else { s })
}
