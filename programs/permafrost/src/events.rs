//! Emitted events.

use anchor_lang::prelude::*;

/// A price update was accepted and the feed's key rotated.
#[event]
pub struct PriceUpdated {
    /// Feed account that was updated.
    pub feed: Pubkey,
    /// Position of the signature that authorised this update.
    pub seq: u64,
    /// Accepted price mantissa.
    pub price: i64,
    /// Accepted exponent.
    pub expo: i32,
    /// Pool liquidity in whole USD at publish time.
    pub liquidity_usd: u64,
    /// Publisher clock at signing time.
    pub publish_ts: i64,
}
