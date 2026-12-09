//! Create a vault, anchored to its first Winternitz key and its policy.

use anchor_lang::prelude::*;
use pq_core::{vault_seed_hash, WOTS_KEY_LEN};

use crate::{
    constants::VAULT_SEED,
    error::PermafrostError,
    events::VaultOpened,
    state::{day_of, Feed, Vault, VaultMode},
};

#[derive(Accounts)]
#[instruction(key0: [u8; WOTS_KEY_LEN], owner_ed25519: Pubkey, daily_limit_usd_e6: u64)]
pub struct OpenVault<'info> {
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(
        init,
        payer = payer,
        space = 8 + Vault::INIT_SPACE,
        seeds = [
            VAULT_SEED,
            &vault_seed_hash(
                &key0,
                &owner_ed25519.to_bytes(),
                &feed.key().to_bytes(),
                daily_limit_usd_e6,
            )
        ],
        bump
    )]
    pub vault: Account<'info, Vault>,
    /// The feed that will price the hot key's cap.
    ///
    /// Typed as `Account<Feed>`, so Anchor checks it is a real `Feed` owned by
    /// this program. Without that, a vault could be opened against an attacker
    /// account that reports any price it likes, which is the whole cap.
    pub feed: Account<'info, Feed>,
    pub system_program: Program<'info, System>,
}

pub fn handle_open_vault(
    ctx: Context<OpenVault>,
    key0: [u8; WOTS_KEY_LEN],
    owner_ed25519: Pubkey,
    daily_limit_usd_e6: u64,
) -> Result<()> {
    // A vault with an owner but a zero allowance is a configuration mistake
    // that looks like a working hybrid vault: every hot-key withdrawal would
    // fail. Refuse it rather than create a confusing account.
    require!(
        owner_ed25519 == Pubkey::default() || daily_limit_usd_e6 > 0,
        PermafrostError::ZeroAmount
    );

    let vault = &mut ctx.accounts.vault;
    vault.current_key = key0;
    vault.seq = 0;
    // No owner means there is no hot path to cap, so the vault starts locked.
    vault.mode = if owner_ed25519 == Pubkey::default() {
        VaultMode::PqOnly
    } else {
        VaultMode::Hybrid
    };
    vault.owner_ed25519 = owner_ed25519;
    vault.feed = ctx.accounts.feed.key();
    vault.daily_limit_usd_e6 = daily_limit_usd_e6;
    vault.window_day = day_of(Clock::get()?.unix_timestamp);
    vault.spent_usd_e6 = 0;
    vault.bump = ctx.bumps.vault;

    emit!(VaultOpened {
        vault: vault.key(),
        owner_ed25519,
        feed: vault.feed,
        daily_limit_usd_e6,
        mode: vault.mode as u8,
    });
    Ok(())
}
