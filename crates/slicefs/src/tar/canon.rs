//! The canonical tar writer, version 1 (D-3 of Phase 49).
//!
//! The writer is a pure function of a list of entries: the same entries give
//! the same bytes, on each host and in each release. A name made from the
//! hash of these bytes thus stays true. It uses only `std`, so an update of a
//! crate can never change its bytes.
//!
//! # The version 1 contract
//!
//! These rules are a one-way contract. The golden vectors in
//! `tests/fixtures/tar-v1/` are part of it. A change of any byte needs a
//! version 2 writer; never change version 1.
//!
//! 1. POSIX ustar headers: magic `ustar` and NUL, version `00`. A pax
//!    extended header (typeflag `x`) comes before the ustar header only when
//!    a value does not fit: a path of more than 100 bytes, a link target of
//!    more than 100 bytes, a size of 8 GiB (8^11 bytes) or more, a uid or gid
//!    above 0o7777777, an mtime below 0 or at 8^11 or above. The ustar
//!    `prefix` field is never used (all NUL).
//! 2. The pax header: name `././@PaxHeader`, uid 0, gid 0, mode 0o644,
//!    mtime 0, size = the byte count of its records. The records come in
//!    this order, each only when needed: `hdrcharset` (rule 14), `path`,
//!    `linkpath`, `size`, `uid`, `gid`, `mtime`. Never `atime`, `ctime` or a `SCHILY` key. A record is
//!    `"<len> <key>=<value>\n"`, where `<len>` is the decimal length of the
//!    whole record, its own digits included. NUL bytes pad the records to a
//!    512-byte boundary.
//! 3. Numeric fields: octal digits with leading zeros, then one NUL (mode,
//!    uid, gid: 7 digits; size, mtime: 11 digits). The checksum: 6 octal
//!    digits, NUL, space; it is the sum of the header bytes with the checksum
//!    field read as 8 spaces. `devmajor` and `devminor`: 7 octal digits and
//!    NUL for a char or block device, else 7 zeros and NUL.
//! 4. Owner: numeric uid and gid; `uname` and `gname` all NUL. The mode
//!    field holds `mode & 0o7777` only.
//! 5. Order: the caller gives the entries in canonical order (depth first;
//!    the entries of a directory in byte order of their names; a directory
//!    before its children; no entry for the root). Paths are relative, with
//!    no `./` at the start. A directory path ends with `/`: the writer adds
//!    it when the caller gives the path without it. The writer does not check
//!    the order; the walker of the stored tree owns it.
//! 6. Types: file `0`, hard link `1`, symlink `2`, char device `3`, block
//!    device `4`, directory `5`, FIFO `6`. There is no type for a socket.
//! 7. Data: the file bytes, then NUL bytes to the next 512-byte boundary.
//!    The end: two 512-byte zero blocks. No padding to a 10,240-byte record.
//! 8. No extended attributes in version 1.
//! 9. The golden vectors are part of the contract; a change of any byte
//!    makes a version 2 writer.
//! 10. When a pax record holds a value, the ustar field holds: `name` = the
//!     first 100 bytes of the path; `linkname` = the first 100 bytes of the
//!     target; `size`, `uid`, `gid`, `mtime` = all octal zeros of the field
//!     width. A reader that ignores pax thus gets a safe wrong value, never a
//!     wrong length.
//! 11. `size` is 0 for a directory, symlink, hard link, device and FIFO. The
//!     target of a symlink or a hard link goes in `linkname` (or in pax
//!     `linkpath`).
//! 12. mtime is whole seconds: the caller gives the stored seconds and drops
//!     the stored nanoseconds (option M1).
//! 13. A name field of exactly 100 bytes has no NUL at its end.
//! 14. Names and targets are bytes, never `String` (D-4: a name that is not
//!     UTF-8 is kept as raw bytes). A name of at most 100 bytes goes raw in
//!     the ustar field, with no pax record. When a `path` or `linkpath`
//!     record holds a value that is not UTF-8, the pax header gets one
//!     `hdrcharset=BINARY` record as its first record (before `path`), and
//!     the values are the raw bytes (Q-49-1, the POSIX rule). A pax header
//!     with UTF-8 values only has no `hdrcharset` record.

use std::io::{ErrorKind, Read, Write};

/// The size of a tar block.
pub const BLOCK: usize = 512;

/// The end of an archive: two 512-byte zero blocks (rule 7).
pub const END_BLOCKS: [u8; 2 * BLOCK] = [0; 2 * BLOCK];

/// The name of a pax extended header (rule 2).
const PAX_NAME: &[u8] = b"././@PaxHeader";

/// The width of the `name` and `linkname` fields.
const NAME_LEN: usize = 100;

/// The largest value of a 7-digit octal field (mode, uid, gid, devices).
const MAX7: u64 = 0o7777777;

/// The largest value of an 11-digit octal field (size, mtime): 8^11 - 1.
const MAX11: u64 = 0o77777777777;

/// The size of the buffer that copies file data: the RAM of a writer does not
/// grow with the size of a file.
const COPY_BUF: usize = 64 * 1024;

/// One entry of the archive, as the walker of a stored tree gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TarEntry {
    /// The relative path, with no `./` at the start. For a directory, the
    /// path with or without the `/` at the end (the writer adds it).
    pub path: Vec<u8>,
    /// The type of the entry and its type data.
    pub kind: EntryKind,
    /// The mode; the writer keeps only `mode & 0o7777` (rule 4).
    pub mode: u32,
    /// The numeric owner.
    pub uid: u64,
    /// The numeric group.
    pub gid: u64,
    /// The modification time in whole seconds (rule 12).
    pub mtime: i64,
}

/// The type of an entry (rule 6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// A regular file of `size` bytes.
    File { size: u64 },
    /// A directory.
    Dir,
    /// A symbolic link to `target`.
    Symlink { target: Vec<u8> },
    /// A hard link to the earlier entry with path `target`.
    HardLink { target: Vec<u8> },
    /// A character device.
    Char { major: u32, minor: u32 },
    /// A block device.
    Block { major: u32, minor: u32 },
    /// A FIFO (named pipe).
    Fifo,
}

impl EntryKind {
    fn typeflag(&self) -> u8 {
        match self {
            EntryKind::File { .. } => b'0',
            EntryKind::HardLink { .. } => b'1',
            EntryKind::Symlink { .. } => b'2',
            EntryKind::Char { .. } => b'3',
            EntryKind::Block { .. } => b'4',
            EntryKind::Dir => b'5',
            EntryKind::Fifo => b'6',
        }
    }

    /// The data size of the entry (rule 11).
    fn size(&self) -> u64 {
        match self {
            EntryKind::File { size } => *size,
            _ => 0,
        }
    }

    fn target(&self) -> &[u8] {
        match self {
            EntryKind::Symlink { target } | EntryKind::HardLink { target } => target,
            _ => b"",
        }
    }

    fn device(&self) -> (u32, u32) {
        match self {
            EntryKind::Char { major, minor } | EntryKind::Block { major, minor } => (*major, *minor),
            _ => (0, 0),
        }
    }
}

/// An error of the tar writer. After an error from [`TarWriter::entry`], the
/// output holds a part of an entry: drop it.
#[derive(Debug, thiserror::Error)]
pub enum TarError {
    /// The path is empty, starts with `/`, holds a NUL, or ends with `/` (a
    /// directory path may end with one `/`).
    #[error("bad tar entry path {0:?}")]
    BadPath(String),
    /// The link target is empty or holds a NUL.
    #[error("bad link target {0:?}")]
    BadTarget(String),
    /// A device number does not fit in 7 octal digits.
    #[error("device number {0} does not fit in 7 octal digits")]
    DeviceNumber(u32),
    /// A value does not fit in its field (a pax header larger than 8 GiB).
    #[error("the value {value} of {field} does not fit in the tar header")]
    DoesNotFit { field: &'static str, value: i128 },
    /// A file has data of `size` bytes and no data source was given.
    #[error("no data for a file of {0} bytes")]
    MissingData(u64),
    /// A data source was given for an entry that is not a file.
    #[error("data for an entry that is not a file")]
    UnexpectedData,
    /// The data source ended before `expected` bytes.
    #[error("the file data has {got} bytes, the entry says {expected}")]
    ShortData { expected: u64, got: u64 },
    /// The data source has more than `expected` bytes.
    #[error("the file data has more than the {expected} bytes the entry says")]
    LongData { expected: u64 },
    /// The output or the data source failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The ustar fields of one header block.
struct Fields<'a> {
    name: &'a [u8],
    mode: u64,
    uid: u64,
    gid: u64,
    size: u64,
    mtime: u64,
    typeflag: u8,
    linkname: &'a [u8],
    devmajor: u64,
    devminor: u64,
}

/// The header bytes of `e`: the pax header and its records when a value does
/// not fit (rule 1), then the ustar header.
pub fn header_bytes(e: &TarEntry) -> Result<Vec<u8>, TarError> {
    let path = entry_path(e)?;
    let target = e.kind.target();
    if matches!(e.kind, EntryKind::Symlink { .. } | EntryKind::HardLink { .. })
        && (target.is_empty() || target.contains(&0))
    {
        return Err(TarError::BadTarget(String::from_utf8_lossy(target).into_owned()));
    }
    let (major, minor) = e.kind.device();
    for d in [major, minor] {
        if u64::from(d) > MAX7 {
            return Err(TarError::DeviceNumber(d));
        }
    }
    let size = e.kind.size();

    // Rule 1: a pax record for each value that does not fit; rule 10: the
    // ustar field under it holds the first 100 bytes or octal zeros.
    let mut records = Vec::new();
    let pax_path = path.len() > NAME_LEN;
    let pax_link = target.len() > NAME_LEN;
    // Rule 14 (Q-49-1): raw bytes that are not UTF-8 in a pax value.
    if (pax_path && std::str::from_utf8(&path).is_err())
        || (pax_link && std::str::from_utf8(target).is_err())
    {
        pax_record(&mut records, "hdrcharset", b"BINARY");
    }
    if pax_path {
        pax_record(&mut records, "path", &path);
    }
    if pax_link {
        pax_record(&mut records, "linkpath", target);
    }
    let size_field = fits_or_pax(&mut records, "size", size, MAX11);
    let uid_field = fits_or_pax(&mut records, "uid", e.uid, MAX7);
    let gid_field = fits_or_pax(&mut records, "gid", e.gid, MAX7);
    let mtime_field = match u64::try_from(e.mtime) {
        Ok(t) if t <= MAX11 => t,
        _ => {
            pax_record(&mut records, "mtime", e.mtime.to_string().as_bytes());
            0
        }
    };

    let mut out = Vec::with_capacity(2 * BLOCK + records.len() + padding(records.len() as u64));
    if !records.is_empty() {
        let pax = ustar_block(&Fields {
            name: PAX_NAME,
            mode: 0o644,
            uid: 0,
            gid: 0,
            size: records.len() as u64,
            mtime: 0,
            typeflag: b'x',
            linkname: b"",
            devmajor: 0,
            devminor: 0,
        })?;
        out.extend_from_slice(&pax);
        out.extend_from_slice(&records);
        out.extend_from_slice(&END_BLOCKS[..padding(records.len() as u64)]);
    }
    let block = ustar_block(&Fields {
        name: &path,
        mode: u64::from(e.mode & 0o7777),
        uid: uid_field,
        gid: gid_field,
        size: size_field,
        mtime: mtime_field,
        typeflag: e.kind.typeflag(),
        linkname: target,
        devmajor: u64::from(major),
        devminor: u64::from(minor),
    })?;
    out.extend_from_slice(&block);
    Ok(out)
}

/// `value` when it is at most `max`; else a pax record of `key` and 0 for the
/// ustar field (rules 1 and 10).
fn fits_or_pax(records: &mut Vec<u8>, key: &str, value: u64, max: u64) -> u64 {
    if value <= max {
        return value;
    }
    pax_record(records, key, value.to_string().as_bytes());
    0
}

/// Adds the pax record `"<len> <key>=<value>\n"` to `records` (rule 2).
/// `<len>` is the length of the whole record, its own digits included. The
/// value is written as raw bytes (rule 14).
fn pax_record(records: &mut Vec<u8>, key: &str, value: &[u8]) {
    // " key=value\n" without the length digits.
    let base = 1 + key.len() + 1 + value.len() + 1;
    let mut len = base;
    loop {
        let next = base + len.to_string().len();
        if next == len {
            break;
        }
        len = next;
    }
    records.extend_from_slice(len.to_string().as_bytes());
    records.push(b' ');
    records.extend_from_slice(key.as_bytes());
    records.push(b'=');
    records.extend_from_slice(value);
    records.push(b'\n');
}

/// The NUL bytes after data of `size` bytes, to the next 512-byte boundary.
pub fn padding(size: u64) -> usize {
    let block = BLOCK as u64;
    ((block - size % block) % block) as usize
}

/// The path as it is written: a directory gets a `/` at its end (rule 5).
fn entry_path(e: &TarEntry) -> Result<Vec<u8>, TarError> {
    let is_dir = e.kind == EntryKind::Dir;
    // A directory path may come with its `/`; the bytes are the same.
    let p = match e.path.strip_suffix(b"/") {
        Some(p) if is_dir => p,
        _ => &e.path[..],
    };
    if p.is_empty() || p[0] == b'/' || p[p.len() - 1] == b'/' || p.contains(&0) {
        return Err(TarError::BadPath(String::from_utf8_lossy(&e.path).into_owned()));
    }
    let mut path = p.to_vec();
    if is_dir {
        path.push(b'/');
    }
    Ok(path)
}

/// One ustar header block (rules 1, 3, 4 and 13). The caller makes sure
/// that each numeric value fits its field.
fn ustar_block(f: &Fields<'_>) -> Result<[u8; BLOCK], TarError> {
    let mut h = [0u8; BLOCK];
    put_name(&mut h[0..100], f.name);
    octal(&mut h[100..108], f.mode, "mode")?;
    octal(&mut h[108..116], f.uid, "uid")?;
    octal(&mut h[116..124], f.gid, "gid")?;
    octal(&mut h[124..136], f.size, "size")?;
    octal(&mut h[136..148], f.mtime, "mtime")?;
    h[148..156].fill(b' ');
    h[156] = f.typeflag;
    put_name(&mut h[157..257], f.linkname);
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    // uname 265..297 and gname 297..329 stay NUL (rule 4).
    octal(&mut h[329..337], f.devmajor, "devmajor")?;
    octal(&mut h[337..345], f.devminor, "devminor")?;
    // prefix 345..500 and the pad stay NUL (rule 1).
    let sum: u64 = h.iter().map(|&b| u64::from(b)).sum();
    octal(&mut h[148..155], sum, "checksum")?;
    h[155] = b' ';
    Ok(h)
}

/// The first 100 bytes of `name`; NUL bytes fill the rest (rule 13: no NUL
/// after a name of exactly 100 bytes).
fn put_name(field: &mut [u8], name: &[u8]) {
    let n = name.len().min(field.len());
    field[..n].copy_from_slice(&name[..n]);
}

/// `value` as octal digits with leading zeros, then one NUL (rule 3).
fn octal(field: &mut [u8], value: u64, name: &'static str) -> Result<(), TarError> {
    let digits = field.len() - 1;
    let mut v = value;
    for b in field[..digits].iter_mut().rev() {
        *b = b'0' + (v & 7) as u8;
        v >>= 3;
    }
    if v != 0 {
        return Err(TarError::DoesNotFit { field: name, value: i128::from(value) });
    }
    field[digits] = 0;
    Ok(())
}

/// A writer of a canonical tar stream. It copies file data through a fixed
/// buffer of 64 KiB, so its RAM does not grow with the size of a file.
pub struct TarWriter<W: Write> {
    out: W,
    buf: Vec<u8>,
}

impl<W: Write> TarWriter<W> {
    /// A writer to `out`.
    pub fn new(out: W) -> Self {
        TarWriter { out, buf: vec![0; COPY_BUF] }
    }

    /// Writes the headers of `e`, then for a file exactly `size` bytes from
    /// `data` and the padding. A file of size 0 may have no data source.
    pub fn entry(&mut self, e: &TarEntry, data: Option<&mut dyn Read>) -> Result<(), TarError> {
        let size = e.kind.size();
        let is_file = matches!(e.kind, EntryKind::File { .. });
        if !is_file && data.is_some() {
            return Err(TarError::UnexpectedData);
        }
        if is_file && size > 0 && data.is_none() {
            return Err(TarError::MissingData(size));
        }
        let header = header_bytes(e)?;
        self.out.write_all(&header)?;
        if let Some(r) = data {
            self.copy_exact(r, size)?;
        }
        self.out.write_all(&END_BLOCKS[..padding(size)])?;
        Ok(())
    }

    /// Writes the two end blocks and gives back the output.
    pub fn finish(mut self) -> Result<W, TarError> {
        self.out.write_all(&END_BLOCKS)?;
        self.out.flush()?;
        Ok(self.out)
    }

    /// Copies exactly `size` bytes from `r`; a source with fewer or more
    /// bytes is an error.
    fn copy_exact(&mut self, r: &mut dyn Read, size: u64) -> Result<(), TarError> {
        let mut left = size;
        while left > 0 {
            let want = self.buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let n = read_some(r, &mut self.buf[..want])?;
            if n == 0 {
                return Err(TarError::ShortData { expected: size, got: size - left });
            }
            self.out.write_all(&self.buf[..n])?;
            left -= n as u64;
        }
        let mut one = [0u8; 1];
        if read_some(r, &mut one)? != 0 {
            return Err(TarError::LongData { expected: size });
        }
        Ok(())
    }
}

/// One `read`, again after an interrupt.
fn read_some(r: &mut dyn Read, buf: &mut [u8]) -> Result<usize, TarError> {
    loop {
        match r.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
}
