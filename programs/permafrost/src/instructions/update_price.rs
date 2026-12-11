//! Accept a Winternitz-signed price update and rotate the feed's key.

use anchor_lang::prelude::*;
use pq_core::{PriceUpdate, WOTS_KEY_LEN, WOTS_SIG_LEN};
use solana_winternitz::{Signature, VerifyingKey};

use crate::{
    constants::{EXPO_MAX, EXPO_MIN, MAX_FUTURE_SKEW_SECS},
    error::PermafrostError,
    events::PriceUpdated,
    state::Feed,
};

/// Only the feed account is passed.
///
/// This is a hard transaction-size constraint, not a style choice: the 849-byte
/// signature leaves roughly 47 bytes of slack in a 1,232-byte transaction, and
/// every extra account key costs 33. The on-chain clock is read through
/// `Clock::get()` (a syscall) precisely so no sysvar account is needed.
///
/// `Account<'info, Feed>` checks both the owning program and the account
/// discriminator, so a look-alike account cannot be substituted.
#[derive(Accounts)]
pub struct UpdatePrice<'info> {
    #[account(mut)]
    pub feed: Account<'info, Feed>,
}

#[allow(clippy::too_many_arguments)]
pub fn handle_update_price(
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
    let feed_address = ctx.accounts.feed.key();
    let clock = Clock::get()?;
    let feed = &mut ctx.accounts.feed;

    // Position must match exactly. This is what makes the one-time key safe:
    // the chain, not the publisher, decides which key position is live.
    require_eq!(seq, feed.seq, PermafrostError::InvalidSeq);

    require!(price > 0, PermafrostError::InvalidPrice);
    require!(
        (EXPO_MIN..=EXPO_MAX).contains(&expo),
        PermafrostError::InvalidExpo
    );
    require!(
        publish_ts > feed.publish_ts,
        PermafrostError::NonMonotonicPrice
    );
    require!(
        publish_ts <= clock.unix_timestamp.saturating_add(MAX_FUTURE_SKEW_SECS),
        PermafrostError::FuturePrice
    );
    require!(source_ts <= publish_ts, PermafrostError::InvalidSourceTs);

    // Rebuild the exact bytes the publisher signed. Both sides call pq-core, so
    // the layout cannot drift between signer and verifier.
    let program_id_bytes = crate::ID.to_bytes();
    let feed_bytes = feed_address.to_bytes();
    let digest = PriceUpdate {
        program_id: &program_id_bytes,
        feed: &feed_bytes,
        seq,
        price,
        expo,
        liquidity_usd,
        source_ts,
        publish_ts,
        next_key: &next_key,
    }
    .digest();

    let verifying_key = VerifyingKey::ref_from_bytes(&feed.current_key)
        .map_err(|_| error!(PermafrostError::MalformedKeyOrSignature))?;
    let sig = Signature::ref_from_bytes(&signature)
        .map_err(|_| error!(PermafrostError::MalformedKeyOrSignature))?;
    verifying_key
        .verify(&digest, sig)
        .map_err(|_| error!(PermafrostError::InvalidSignature))?;

    feed.price = price;
    feed.expo = expo;
    feed.liquidity_usd = liquidity_usd;
    feed.source_ts = source_ts;
    feed.publish_ts = publish_ts;
    feed.last_update_slot = clock.slot;
    // The signature just verified commits to `next_key`, so the key that signed
    // it is now dead and only position `seq + 1` can act next.
    //
    // `checked_add`, not `saturating_add`: saturating at `u64::MAX` would leave
    // `seq` unchanged, so `seq == feed.seq` would match again and a second
    // signature would be accepted at a position already spent. Two signatures
    // at one Winternitz position let anyone forge a third. The position is
    // unreachable -- 2^64 updates is longer than the universe has run -- but
    // the consequence is the one thing this design exists to prevent, and the
    // vault handlers already spell it this way.
    feed.current_key = next_key;
    feed.seq = seq.checked_add(1).ok_or(PermafrostError::MathOverflow)?;

    emit!(PriceUpdated {
        feed: feed_address,
        seq,
        price,
        expo,
        liquidity_usd,
        publish_ts,
    });
    Ok(())
}
