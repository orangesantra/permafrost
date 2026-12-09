//! The price feed account.

use anchor_lang::prelude::*;
use pq_core::WOTS_KEY_LEN;

/// A single dual-signed price feed.
///
/// `current_key` is the Winternitz verifying key for position `seq`. Each
/// accepted update commits to the key for `seq + 1`, so a signature is spent
/// the moment it lands and replaying it fails on both `seq` and the key.
#[account]
#[derive(InitSpace)]
pub struct Feed {
    /// Keccak-256 of the publisher's ML-DSA public key. Binds off-chain
    /// attestations to this on-chain feed.
    pub publisher_id: [u8; 32],
    /// Keccak-256 of the feed label, or the SPL mint bytes.
    pub feed_id: [u8; 32],
    /// Winternitz verifying key authorised for position `seq`.
    pub current_key: [u8; WOTS_KEY_LEN],
    /// Next expected key position.
    pub seq: u64,
    /// Price mantissa.
    pub price: i64,
    /// Base-10 exponent applied to `price`.
    pub expo: i32,
    /// Pool liquidity in whole USD, or 0 when not applicable.
    pub liquidity_usd: u64,
    /// CoinGecko's `last_updated_at` for the accepted price.
    pub source_ts: i64,
    /// Publisher clock when the accepted price was signed.
    pub publish_ts: i64,
    /// Slot in which the feed was last updated.
    pub last_update_slot: u64,
    /// PDA bump.
    pub bump: u8,
}

impl Feed {
    /// Seconds since this feed was last updated, per the publisher clock.
    pub fn age_secs(&self, now: i64) -> i64 {
        now.saturating_sub(self.publish_ts)
    }
}
