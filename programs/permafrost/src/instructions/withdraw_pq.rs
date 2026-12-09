//! Withdraw lamports on the authority of a Winternitz one-time signature.
//!
//! This path has **no oracle dependency**. If the publisher stops, or the feed
//! goes stale, or the price is wrong, the hash-based owner can still empty the
//! vault. That is deliberate: the quantum-safe path must not be able to fail
//! because an off-chain service did.

use anchor_lang::prelude::*;
use pq_core::{VaultAction, VaultActionKind, WOTS_KEY_LEN, WOTS_SIG_LEN};
use solana_winternitz::{Signature, VerifyingKey};

use crate::{error::PermafrostError, events::WithdrawnPq, state::Vault};

/// Exactly two accounts, and no room for a third.
///
/// The 849-byte signature leaves about 9 bytes of slack in a 1,232-byte
/// transaction and each extra account key costs 33, so this list is fixed by
/// measurement (`docs/decisions.md` D5). The destination is a bare
/// `UncheckedAccount` because it may be any address, including one that does
/// not exist yet; the signed message is what authorises it.
#[derive(Accounts)]
pub struct WithdrawPq<'info> {
    #[account(mut)]
    pub vault: Account<'info, Vault>,
    /// CHECK: validated against the destination inside the signed message.
    #[account(mut)]
    pub destination: UncheckedAccount<'info>,
}

pub fn handle_withdraw_pq(
    ctx: Context<WithdrawPq>,
    seq: u64,
    amount: u64,
    next_key: [u8; WOTS_KEY_LEN],
    signature: [u8; WOTS_SIG_LEN],
) -> Result<()> {
    let vault = &mut ctx.accounts.vault;
    require!(amount > 0, PermafrostError::ZeroAmount);
    // The on-chain seq *is* the key position, so this rejects a replay before
    // any signature work is done.
    require!(seq == vault.seq, PermafrostError::InvalidSeq);

    let destination = ctx.accounts.destination.key();
    // The digest is built from the destination account that was *submitted*, so
    // a relayer swapping in its own address produces a digest the signature
    // does not cover, and verification fails. That is the entire binding:
    // there is no separate equality check, and adding one would mean carrying
    // the signed destination as another 32-byte argument purely to compare it
    // against this account key.
    //
    // Worth knowing when reading logs: a redirected withdrawal reports
    // `InvalidSignature`, not `WrongDestination`.
    let action = VaultAction {
        program_id: &crate::ID.to_bytes(),
        vault: &vault.key().to_bytes(),
        seq,
        action: VaultActionKind::WithdrawSol,
        amount,
        destination: &destination.to_bytes(),
        next_key: &next_key,
    };
    let digest = action.digest();

    let verifying_key = VerifyingKey::ref_from_bytes(&vault.current_key)
        .map_err(|_| error!(PermafrostError::MalformedKeyOrSignature))?;
    let sig = Signature::ref_from_bytes(&signature)
        .map_err(|_| error!(PermafrostError::MalformedKeyOrSignature))?;
    verifying_key
        .verify(&digest, sig)
        .map_err(|_| error!(PermafrostError::InvalidSignature))?;

    // The account must stay rent-exempt or the runtime would delete it, taking
    // the key chain with it.
    let info = vault.to_account_info();
    let minimum = Rent::get()?.minimum_balance(info.data_len());
    let remaining = info
        .lamports()
        .checked_sub(amount)
        .ok_or(PermafrostError::MathOverflow)?;
    require!(remaining >= minimum, PermafrostError::RentFloor);

    // No CPI: this program owns the vault PDA, so it may debit it directly
    // (`plan.md` §6.2). That is what keeps the account list at two.
    **info.try_borrow_mut_lamports()? -= amount;
    **ctx.accounts.destination.try_borrow_mut_lamports()? += amount;

    // The verified signature commits to `next_key`, so the key that authorised
    // this withdrawal is now spent and only position `seq + 1` can act.
    vault.current_key = next_key;
    vault.seq = seq.checked_add(1).ok_or(PermafrostError::MathOverflow)?;

    emit!(WithdrawnPq {
        vault: vault.key(),
        seq,
        destination,
        amount,
    });
    Ok(())
}
