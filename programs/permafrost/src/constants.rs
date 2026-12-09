//! Seeds and policy constants.

/// PDA seed prefix for feed accounts.
pub const FEED_SEED: &[u8] = b"feed";

/// PDA seed prefix for vault accounts.
pub const VAULT_SEED: &[u8] = b"vault";

pub use pq_core::{EXPO_MAX, EXPO_MIN, MAX_FUTURE_SKEW_SECS, MAX_STALENESS_SECS};
