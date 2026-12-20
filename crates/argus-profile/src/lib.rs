//! Recorded profiles: where a program really spends its time.
//!
//! A profiler writes the call stacks it saw. [`read`] turns the files of the
//! common profilers into one [`Profile`], a call tree with own and total
//! weights. [`map`] ties its frames to the symbols of the code graph, [`block`]
//! writes the short text an agent gets, and [`layout`] places the rectangles of
//! a flame graph.
//!
//! The crate has no database, no user interface and no network. It reads the
//! bytes it is given and, for [`map`], source files under the folder it is given.
//!
//! The rules:
//! * A broken file is an error with a sentence that says what is wrong. Nothing
//!   here panics on what a file holds, and no tree is walked by recursion.
//! * A frame gets a symbol only when one symbol fits. What fits several, or
//!   none, stays without one and is counted.
//! * What was left out (small calls, very deep stacks) is counted in the profile.

mod block;
mod code;
mod layout;
mod library;
mod map;
mod names;
mod outline;
mod profile;
mod read;
mod speed;

pub use block::{block, block_or_reason, estimate_tokens, Silence};
pub use code::{text_hash, text_hashes};
pub use layout::{layout, Rect};
pub use map::{map, Change, FrameMap, How, Inlined, LineShare, Mapped, Place, Share, SymbolShare};
pub use profile::{Format, Frame, Node, Profile, Unit, MAX_BYTES, MAX_DEPTH, MAX_NODES, OTHER};
pub use read::{cpuprofile, firefox, folded, format_of, pprof, read, read_with_symbols, speedscope};
pub use speed::about_speed;
