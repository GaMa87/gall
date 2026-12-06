//! Shared rules for reading file content from a Drop Portal offer.
//!
//! The serving side looks up the file length and revision in its own offer.
//! It must authorize the peer and resolve the offer and entry IDs before
//! applying these range checks. A revision identifies a single offered
//! version of an entry and must change if that version becomes unavailable.

pub mod offer;
pub mod receive;
pub mod secure;
pub mod session;
mod thumbnail;
pub mod wire;

use std::ops::Range;

/// The current protocol version. Negotiate the version before decoding requests.
pub const PROTOCOL_VERSION: u16 = 5;

/// Prevents one request from reserving an unbounded amount of memory.
pub const MAX_READ_BYTES: u32 = 4 * 1024 * 1024;

/// A byte range within one entry in one offer. These IDs are interpreted
/// relative to the authenticated session by the serving side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReadRequest {
    pub offer_id: u64,
    pub entry_id: u64,
    pub revision: u64,
    pub offset: u64,
    pub length: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    RevisionChanged,
    InvalidLength,
    OutsideFile,
}

impl ReadRequest {
    /// Returns the exact range to read from the resolved entry.
    /// Empty files complete without a read request.
    pub fn checked_range(
        &self,
        offered_revision: u64,
        offered_size: u64,
    ) -> Result<Range<u64>, ReadError> {
        if self.revision != offered_revision {
            return Err(ReadError::RevisionChanged);
        }
        if !(1..=MAX_READ_BYTES).contains(&self.length) {
            return Err(ReadError::InvalidLength);
        }
        let end = self
            .offset
            .checked_add(u64::from(self.length))
            .filter(|&end| end <= offered_size)
            .ok_or(ReadError::OutsideFile)?;
        Ok(self.offset..end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: ReadRequest = ReadRequest {
        offer_id: 1,
        entry_id: 2,
        revision: 3,
        offset: 10,
        length: 5,
    };

    #[test]
    fn accepts_the_exact_tail_of_an_offered_file() {
        assert_eq!(REQUEST.checked_range(3, 15), Ok(10..15));
    }

    #[test]
    fn rejects_a_resume_request_for_an_outdated_revision() {
        assert_eq!(
            REQUEST.checked_range(4, 15),
            Err(ReadError::RevisionChanged)
        );
    }

    #[test]
    fn rejects_unbounded_and_empty_reads() {
        for length in [0, MAX_READ_BYTES + 1] {
            let request = ReadRequest { length, ..REQUEST };
            assert_eq!(
                request.checked_range(3, u64::MAX),
                Err(ReadError::InvalidLength)
            );
        }
    }

    #[test]
    fn rejects_reads_that_cross_eof_or_wrap_the_offset() {
        assert_eq!(REQUEST.checked_range(3, 14), Err(ReadError::OutsideFile));
        let request = ReadRequest {
            offset: u64::MAX,
            ..REQUEST
        };
        assert_eq!(
            request.checked_range(3, u64::MAX),
            Err(ReadError::OutsideFile)
        );
    }
}
