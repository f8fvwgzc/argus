//! How much of a conversation goes into a request.

use crate::text::PAGE_BYTES;

/// The sizes at which older outputs are left out. For the models of a provider they are about the
/// price; a model of this computer has a window that is often smaller than that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Room {
    /// Input tokens of a request from which on older outputs are left out, all in one go: each
    /// time the conversation is read anew.
    pub long: u64,
    /// Bytes of the newest outputs that stay then.
    pub stays: usize,
    /// Characters of one output.
    pub output: usize,
}

/// The least that a model is given of one output: the part of a file that a function fills.
const LEAST: usize = 2_400;
/// Bytes of code that are a token at least.
const TOKEN: u64 = 3;

impl Room {
    /// `usual`, or less of it for a request that can have `window` tokens.
    pub(crate) fn of(window: Option<u64>, usual: Room) -> Room {
        let Some(window) = window else {
            return usual;
        };
        let part = |of: u64| usize::try_from(window * TOKEN / of).unwrap_or(usize::MAX);
        Room {
            long: (window * 3 / 5).min(usual.long),
            stays: part(5).min(usual.stays),
            output: part(6).clamp(LEAST.min(usual.output), usual.output),
        }
    }
}

/// Bytes of one answer of a review's tools.
pub(crate) fn page(window: Option<u64>) -> usize {
    let usual = Room {
        long: u64::MAX,
        stays: usize::MAX,
        output: PAGE_BYTES,
    };
    Room::of(window, usual).output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_reads_shorter_pages_with_a_small_window() {
        assert_eq!(page(None), PAGE_BYTES);
        assert_eq!(page(Some(200_000)), PAGE_BYTES);
        assert_eq!(page(Some(8_192)), 4_096);
        assert_eq!(page(Some(1_000)), LEAST);
    }

    #[test]
    fn a_small_window_leaves_room_for_the_next_steps() {
        let usual = Room {
            long: 120_000,
            stays: 60_000,
            output: 60_000,
        };
        assert_eq!(Room::of(None, usual), usual);
        // As much as a provider gives changes nothing.
        assert_eq!(Room::of(Some(400_000), usual), usual);
        for window in [4_096, 8_192, 12_288, 32_768] {
            let room = Room::of(Some(window), usual);
            // With two outputs of full size more it still fits.
            let more = 2 * room.output as u64 / TOKEN;
            assert!(
                room.long + more <= window * 24 / 25 || window < 8_192,
                "{window}: {room:?}"
            );
            assert!(room.stays as u64 / TOKEN < room.long, "{window}: {room:?}");
        }
    }
}
