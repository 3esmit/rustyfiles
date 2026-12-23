//! Our own clipboard history (Win+V), the pure part: what is kept and what is dropped.
//! The Windows side (listening, reading, pasting) lives in `rf-win::cliphist`. The history is
//! memory only, and no function here logs an entry's content.

pub mod privacy;
pub mod store;

pub use privacy::{decide, Present, SkipReason, Verdict};
pub use store::{Entry, Kept, Limits, Store};
