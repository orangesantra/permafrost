//! The migration vault.

use anchor_lang::prelude::*;
use pq_core::WOTS_KEY_LEN;

/// How the vault may be spent.
/// Variant order is the on-chain encoding: borsh writes the declaration index,
/// so `Hybrid` is 0 and `PqOnly` is 1. Explicit `= 0` / `= 1` discriminants
/// would say so more loudly but Anchor's IDL generator rejects them, so the
/// guarantee is enforced by `v0_vault_mode_encoding_is_pinned` instead —
/// inserting a variant above `PqOnly` would renumber it and could silently
/// unlock a vault that had been locked down.
#[derive(AnchorSerialize, AnchorDeserialize, InitSpace, Clone, Copy, PartialEq, Eq, Debug)]
pub enum VaultMode {
    /// Both paths live: the hash-based key without limit, the Ed25519 hot key
    /// capped in USD per day.
    Hybrid,
    /// Hash-based only. One-way — there is no instruction back to `Hybrid`,
    /// because an attacker who breaks the Ed25519 key must not be able to
    /// re-enable it.
    PqOnly,
}

#[account]
#[derive(InitSpace)]
pub struct Vault {
    /// Verifying key for position [`Vault::seq`].
    pub current_key: [u8; WOTS_KEY_LEN],
    /// Key position. As with the feed, this *is* the counter.
    pub seq: u64,
    pub mode: VaultMode,
    /// Ed25519 hot key. `Pubkey::default()` means there is none.
    pub owner_ed25519: Pubkey,
    /// The feed that prices the hot key's daily cap.
    pub feed: Pubkey,
    /// Daily allowance for the hot key, USD × 1e6.
    pub daily_limit_usd_e6: u64,
    /// `unix_timestamp / 86_400` of the window `spent_usd_e6` belongs to.
    pub window_day: i64,
    /// Spent against the cap in the current window, USD × 1e6.
    pub spent_usd_e6: u64,
    pub bump: u8,
}

impl Vault {
    /// Whether the Ed25519 path is usable at all.
    pub fn hot_key_enabled(&self) -> bool {
        self.mode == VaultMode::Hybrid && self.owner_ed25519 != Pubkey::default()
    }

    /// Remaining allowance for `now`, accounting for a window that has rolled
    /// over since `spent_usd_e6` was last written.
    ///
    /// Read-only: it does not persist the rollover, so callers must still
    /// update `window_day` when they spend.
    pub fn remaining_usd_e6(&self, now: i64) -> u64 {
        if day_of(now) != self.window_day {
            self.daily_limit_usd_e6
        } else {
            self.daily_limit_usd_e6.saturating_sub(self.spent_usd_e6)
        }
    }
}

/// Day index a timestamp falls in. Floors toward negative infinity so a
/// pre-epoch clock cannot land two different days in the same bucket.
pub fn day_of(unix_ts: i64) -> i64 {
    unix_ts.div_euclid(86_400)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::AnchorSerialize;

    fn encoded(mode: VaultMode) -> Vec<u8> {
        let mut out = Vec::new();
        mode.serialize(&mut out).expect("VaultMode serialises");
        out
    }

    /// The stored byte for each mode, pinned.
    ///
    /// `withdraw_ed25519` refuses unless `mode == Hybrid`. If a future variant
    /// were inserted above `PqOnly`, a vault stored as locked would deserialise
    /// as something else and the refusal could stop applying — so the mapping
    /// is a compatibility guarantee, not an implementation detail.
    #[test]
    fn v0_vault_mode_encoding_is_pinned() {
        assert_eq!(encoded(VaultMode::Hybrid), vec![0]);
        assert_eq!(encoded(VaultMode::PqOnly), vec![1]);
        assert_eq!(VaultMode::Hybrid as u8, 0);
        assert_eq!(VaultMode::PqOnly as u8, 1);
    }

    #[test]
    fn v0_day_boundaries_floor_toward_negative_infinity() {
        assert_eq!(day_of(0), 0);
        assert_eq!(day_of(86_399), 0);
        assert_eq!(day_of(86_400), 1);
        // A pre-epoch clock must not share a bucket with day 0, or a window
        // could be reset twice and double the allowance.
        assert_eq!(day_of(-1), -1);
        assert_eq!(day_of(-86_400), -1);
        assert_eq!(day_of(-86_401), -2);
    }
}
