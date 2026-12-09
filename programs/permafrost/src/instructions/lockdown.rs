//! Permanently disable the Ed25519 path.
//!
//! One-way by design. The whole point is that someone who has broken the hot
//! key cannot undo this, so there is no instruction back to `Hybrid`.

use anchor_lang::prelude::*;
use pq_core::{VaultAction, VaultActionKind, WOTS_KEY_LEN, WOTS_SIG_LEN};
use solana_winternitz::{Signature, VerifyingKey};

use crate::{
    error::PermafrostError,
    events::LockedDown,
    state::{Vault, VaultMode},
};

#[derive(Accounts)]
pub struct Lockdown<'info> {
    #[account(mut)]
    pub vault: Account<'info, Vault>,
}

pub fn handle_lockdown(
    ctx: Context<Lockdown>,
    seq: u64,
    next_key: [u8; WOTS_KEY_LEN],
    signature: [u8; WOTS_SIG_LEN],
) -> Result<()> {
    let vault = &mut ctx.accounts.vault;
    require!(seq == vault.seq, PermafrostError::InvalidSeq);

    // `Lockdown` carries no amount or destination, but both fields are still
    // signed — as zeroes — so this message can never be reinterpreted as a
    // withdrawal, and a withdrawal can never be replayed as a lockdown. The
    // action discriminant is what separates them.
    let action = VaultAction {
        program_id: &crate::ID.to_bytes(),
        vault: &vault.key().to_bytes(),
        seq,
        action: VaultActionKind::Lockdown,
        amount: 0,
        destination: &[0u8; 32],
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

    vault.mode = VaultMode::PqOnly;
    vault.current_key = next_key;
    vault.seq = seq.checked_add(1).ok_or(PermafrostError::MathOverflow)?;

    emit!(LockedDown {
        vault: vault.key(),
        seq,
    });
    Ok(())
}
