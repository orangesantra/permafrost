//! Withdraw on the authority of the Ed25519 hot key, inside a USD daily cap.
//!
//! This is the quantum-*vulnerable* path, kept deliberately small. An attacker
//! who breaks this key gets the daily allowance, not the vault — and the
//! hash-based owner can call `lockdown` to close it permanently.

use anchor_lang::prelude::*;
use pq_core::usd_e6_for_lamports;

use crate::{
    constants::MAX_STALENESS_SECS,
    error::PermafrostError,
    events::WithdrawnEd25519,
    state::{day_of, Feed, Vault},
};

#[derive(Accounts)]
pub struct WithdrawEd25519<'info> {
    pub owner: Signer<'info>,
    #[account(mut)]
    pub vault: Account<'info, Vault>,
    /// The feed this vault was opened against. Checked by address below, not
    /// merely by type: any `Feed` would typecheck, and a cheap attacker-run
    /// feed reporting a huge price would make the cap meaningless.
    pub feed: Account<'info, Feed>,
    /// CHECK: lamports go to the owner, which the signer check already fixes.
    #[account(mut)]
    pub destination: UncheckedAccount<'info>,
}

pub fn handle_withdraw_ed25519(ctx: Context<WithdrawEd25519>, amount: u64) -> Result<()> {
    let clock = Clock::get()?;
    let now = clock.unix_timestamp;
    let feed = &ctx.accounts.feed;
    let vault = &mut ctx.accounts.vault;

    require!(amount > 0, PermafrostError::ZeroAmount);
    require!(
        vault.owner_ed25519 != Pubkey::default(),
        PermafrostError::NoOwner
    );
    require!(
        ctx.accounts.owner.key() == vault.owner_ed25519,
        PermafrostError::NotOwner
    );
    require!(vault.hot_key_enabled(), PermafrostError::VaultLocked);
    require!(feed.key() == vault.feed, PermafrostError::WrongFeed);
    // The funds must go to the owner. Allowing an arbitrary destination would
    // let a stolen key sweep to an attacker address, and the owner can forward
    // the lamports afterwards anyway.
    require!(
        ctx.accounts.destination.key() == vault.owner_ed25519,
        PermafrostError::WrongDestination
    );

    // A stale feed is the dangerous case: the cap is only as good as the price
    // behind it, and a frozen price lets a falling market turn a $100 cap into
    // far more than $100 of SOL. The PQ path has no such check because it has
    // no cap to subvert.
    let age = now.saturating_sub(feed.publish_ts);
    require!(
        feed.publish_ts > 0 && age <= MAX_STALENESS_SECS,
        PermafrostError::StalePrice
    );

    let usd_e6 = usd_e6_for_lamports(amount, feed.price, feed.expo)
        .map_err(|_| error!(PermafrostError::MathOverflow))?;

    // Roll the window over before charging, so the first withdrawal of a new
    // day is not refused by yesterday's spending.
    let today = day_of(now);
    if today != vault.window_day {
        vault.window_day = today;
        vault.spent_usd_e6 = 0;
    }
    let spent = vault
        .spent_usd_e6
        .checked_add(usd_e6)
        .ok_or(PermafrostError::MathOverflow)?;
    require!(
        spent <= vault.daily_limit_usd_e6,
        PermafrostError::DailyLimitExceeded
    );

    let info = vault.to_account_info();
    let minimum = Rent::get()?.minimum_balance(info.data_len());
    let remaining = info
        .lamports()
        .checked_sub(amount)
        .ok_or(PermafrostError::MathOverflow)?;
    require!(remaining >= minimum, PermafrostError::RentFloor);

    **info.try_borrow_mut_lamports()? -= amount;
    **ctx.accounts.destination.try_borrow_mut_lamports()? += amount;

    vault.spent_usd_e6 = spent;

    emit!(WithdrawnEd25519 {
        vault: vault.key(),
        amount,
        usd_e6,
        spent_usd_e6: spent,
        price: feed.price,
        expo: feed.expo,
    });
    Ok(())
}
