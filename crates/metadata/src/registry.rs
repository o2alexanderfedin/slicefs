//! The ref registry of a store (REG-01). This file holds only the
//! identifier that the `RootUpdate` record needs; the registry itself is
//! added by later plans of Phase 31.

use std::fmt;

/// The 16-byte identifier of a ref (a UUID).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RefId(pub [u8; 16]);

impl RefId {
    /// No ref: all zero bytes. A store that no ref owns (a detached store).
    pub const NIL: RefId = RefId([0; 16]);

    /// The 16 bytes.
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// Lowercase hyphenated UUID text: 8-4-4-4-12 hex digits.
impl fmt::Display for RefId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_is_a_hyphenated_uuid() {
        let id = RefId([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
        assert_eq!(id.to_string(), "01234567-89ab-cdef-0123-456789abcdef");
        assert_eq!(RefId::NIL.to_string(), "00000000-0000-0000-0000-000000000000");
    }
}
