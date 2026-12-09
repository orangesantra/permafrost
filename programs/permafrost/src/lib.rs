//! Permafrost: a quantum-safe price oracle and migration vault.
//!
//! Authorisation is hash-based (Winternitz one-time signatures, verified
//! on-chain) rather than Ed25519. See `plan.md` for the full design and
//! `docs/decisions.md` for the measured constraints behind it.

pub mod constants;
pub mod error;
pub mod events;
pub mod instructions;
pub mod state;

use anchor_lang::prelude::*;
use pq_core::{WOTS_KEY_LEN, WOTS_SIG_LEN};

/// Re-exported so integration tests and clients share one layout definition.
pub use pq_core;

pub use constants::*;
pub use instructions::*;
pub use state::*;

declare_id!("D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD");

#[program]
pub mod permafrost {
    use super::*;

    /// Create a feed anchored to its first Winternitz key.
    pub fn init_feed(
        ctx: Context<InitFeed>,
        publisher_id: [u8; 32],
        feed_id: [u8; 32],
        key0: [u8; WOTS_KEY_LEN],
    ) -> Result<()> {
        instructions::init_feed::handle_init_feed(ctx, publisher_id, feed_id, key0)
    }

    /// Accept a Winternitz-signed price update and rotate the feed's key.
    #[allow(clippy::too_many_arguments)]
    pub fn update_price(
        ctx: Context<UpdatePrice>,
        seq: u64,
        price: i64,
        expo: i32,
        liquidity_usd: u64,
        source_ts: i64,
        publish_ts: i64,
        next_key: [u8; WOTS_KEY_LEN],
        signature: [u8; WOTS_SIG_LEN],
    ) -> Result<()> {
        instructions::update_price::handle_update_price(
            ctx,
            seq,
            price,
            expo,
            liquidity_usd,
            source_ts,
            publish_ts,
            next_key,
            signature,
        )
    }

    /// Create a vault. All policy is in the PDA seed, so a front-runner cannot
    /// open this address with a feed they control or a zero allowance.
    pub fn open_vault(
        ctx: Context<OpenVault>,
        key0: [u8; WOTS_KEY_LEN],
        owner_ed25519: Pubkey,
        daily_limit_usd_e6: u64,
    ) -> Result<()> {
        instructions::open_vault::handle_open_vault(ctx, key0, owner_ed25519, daily_limit_usd_e6)
    }

    /// Add lamports to a vault.
    pub fn deposit(ctx: Context<Deposit>, amount: u64) -> Result<()> {
        instructions::deposit::handle_deposit(ctx, amount)
    }

    /// Withdraw on a Winternitz signature. No oracle dependency.
    pub fn withdraw_pq(
        ctx: Context<WithdrawPq>,
        seq: u64,
        amount: u64,
        next_key: [u8; WOTS_KEY_LEN],
        signature: [u8; WOTS_SIG_LEN],
    ) -> Result<()> {
        instructions::withdraw_pq::handle_withdraw_pq(ctx, seq, amount, next_key, signature)
    }

    /// Withdraw with the Ed25519 hot key, inside its USD daily cap.
    pub fn withdraw_ed25519(ctx: Context<WithdrawEd25519>, amount: u64) -> Result<()> {
        instructions::withdraw_ed25519::handle_withdraw_ed25519(ctx, amount)
    }

    /// Move the vault to `PqOnly`. Irreversible.
    pub fn lockdown(
        ctx: Context<Lockdown>,
        seq: u64,
        next_key: [u8; WOTS_KEY_LEN],
        signature: [u8; WOTS_SIG_LEN],
    ) -> Result<()> {
        instructions::lockdown::handle_lockdown(ctx, seq, next_key, signature)
    }
}
