//! The bytes of an object, a log record and the head in the store.
//!
//! An object is a header and then one zstd frame. A log record is a header
//! and then the bytes of the caller. A header is the length of the rest (u32,
//! little endian), the check of that length (8 B) and the check of the rest
//! (8 B). So a reader can tell a write that a crash cut from wrong bytes:
//!
//! - Cut: the bytes end early, and the header is right or is cut too. The
//!   write was never durable, so the thing does not exist.
//! - Bad: anything else that does not fit.
//!
//! An object is stored with an upload, so a crash never cuts it: a cut object
//! is damage. In the place of a removed object there is [`GONE`].
//!
//! The head has the check of its bytes in front. A ref is never cut.

use lab_facade::ObjId;

/// The bytes of a header.
const HEAD: usize = 4 + CHECK + CHECK;
const CHECK: usize = 8;

/// The bytes in the place of a removed object. No cut object looks like this:
/// as a length it is over every limit.
pub(crate) const GONE: &[u8] = b"gone";

/// What the stored bytes are.
pub(crate) enum Stored<'a> {
    /// A crash cut the write.
    Cut,
    /// The bytes are wrong.
    Bad,
    /// The rest after the header. Its check is good.
    Good(&'a [u8]),
}

fn check(data: &[u8]) -> [u8; CHECK] {
    let mut c = [0; CHECK];
    c.copy_from_slice(&ObjId::of(data).0[1..=CHECK]);
    c
}

/// Adds the header.
pub(crate) fn wrap(rest: &[u8]) -> Vec<u8> {
    let len = (rest.len() as u32).to_le_bytes();
    let mut out = Vec::with_capacity(HEAD + rest.len());
    out.extend_from_slice(&len);
    out.extend_from_slice(&check(&len));
    out.extend_from_slice(&check(rest));
    out.extend_from_slice(rest);
    out
}

/// Takes the header off.
pub(crate) fn unwrap(data: &[u8]) -> Stored<'_> {
    if data.len() < HEAD {
        return Stored::Cut;
    }
    let (head, rest) = data.split_at(HEAD);
    let (len, head) = head.split_at(4);
    if head[..CHECK] != check(len) {
        return Stored::Bad;
    }
    let len = u32::from_le_bytes([len[0], len[1], len[2], len[3]]) as usize;
    if rest.len() < len {
        return Stored::Cut;
    }
    if rest.len() > len || head[CHECK..] != check(rest) {
        return Stored::Bad;
    }
    Stored::Good(rest)
}

/// What is after the header, with no check at all. Only for a bug of a test.
pub(crate) fn rest_unchecked(data: &[u8]) -> &[u8] {
    data.get(HEAD..).unwrap_or(&[])
}

/// The frame of an object.
pub(crate) fn compress(data: &[u8]) -> std::io::Result<Vec<u8>> {
    zstd::bulk::compress(data, 1)
}

/// The object of a frame, or `None` when the frame is wrong.
pub(crate) fn decompress(frame: &[u8], most: usize) -> Option<Vec<u8>> {
    zstd::bulk::decompress(frame, most).ok()
}

/// The most bytes of a stored object of `len` bytes, and one more.
pub(crate) fn most_stored(len: usize) -> usize {
    HEAD + zstd::zstd_safe::compress_bound(len) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_cut_is_a_cut_and_each_wrong_byte_is_bad() {
        let good = wrap(b"some bytes");
        assert!(matches!(unwrap(&good), Stored::Good(b"some bytes")));
        for n in 0..good.len() {
            assert!(matches!(unwrap(&good[..n]), Stored::Cut), "{n}");
            let mut bad = good.clone();
            bad[n] ^= 1;
            assert!(matches!(unwrap(&bad), Stored::Bad), "{n}");
        }
        let long = [&good[..], b"x"].concat();
        assert!(matches!(unwrap(&long), Stored::Bad));
        assert!(matches!(unwrap(&wrap(b"")), Stored::Good(b"")));
    }

    #[test]
    fn an_object_round_trips() {
        for data in [vec![], vec![7; 1000], (0..=255).collect()] {
            let frame = compress(&data).unwrap();
            assert!(HEAD + frame.len() < most_stored(data.len()));
            assert_eq!(decompress(&frame, 1000), Some(data));
        }
        assert_eq!(decompress(b"no frame", 1000), None);
    }
}
