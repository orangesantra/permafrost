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

/// A vault was created.
#[event]
pub struct VaultOpened {
    pub vault: Pubkey,
    pub owner_ed25519: Pubkey,
    pub feed: Pubkey,
    pub daily_limit_usd_e6: u64,
    pub mode: u8,
}

/// Lamports were added to a vault.
#[event]
pub struct Deposited {
    pub vault: Pubkey,
    pub from: Pubkey,
    pub amount: u64,
}

/// A withdrawal authorised by a Winternitz signature.
#[event]
pub struct WithdrawnPq {
    pub vault: Pubkey,
    pub seq: u64,
    pub destination: Pubkey,
    pub amount: u64,
}

/// A withdrawal authorised by the Ed25519 hot key, inside the daily cap.
#[event]
pub struct WithdrawnEd25519 {
    pub vault: Pubkey,
    pub amount: u64,
    /// What this withdrawal cost against the cap.
    pub usd_e6: u64,
    /// Total spent in the window after this withdrawal.
    pub spent_usd_e6: u64,
    /// Feed price used, for auditability.
    pub price: i64,
    pub expo: i32,
}

/// The vault moved to `PqOnly`. Irreversible.
#[event]
pub struct LockedDown {
    pub vault: Pubkey,
    pub seq: u64,
}
