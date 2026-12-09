//! Create a feed, anchored to its first Winternitz key.

use anchor_lang::prelude::*;
use pq_core::{feed_seed_hash, WOTS_KEY_LEN};

use crate::{constants::FEED_SEED, state::Feed};

#[derive(Accounts)]
#[instruction(publisher_id: [u8; 32], feed_id: [u8; 32], key0: [u8; WOTS_KEY_LEN])]
pub struct InitFeed<'info> {
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(
        init,
        payer = payer,
        space = 8 + Feed::INIT_SPACE,
        seeds = [FEED_SEED, &feed_seed_hash(&publisher_id, &feed_id, &key0)],
        bump
    )]
    pub feed: Account<'info, Feed>,
    pub system_program: Program<'info, System>,
}

pub fn handle_init_feed(
    ctx: Context<InitFeed>,
    publisher_id: [u8; 32],
    feed_id: [u8; 32],
    key0: [u8; WOTS_KEY_LEN],
) -> Result<()> {
    let feed = &mut ctx.accounts.feed;
    feed.publisher_id = publisher_id;
    feed.feed_id = feed_id;
    feed.current_key = key0;
    feed.seq = 0;
    feed.price = 0;
    feed.expo = 0;
    feed.liquidity_usd = 0;
    feed.source_ts = 0;
    feed.publish_ts = 0;
    feed.last_update_slot = 0;
    feed.bump = ctx.bumps.feed;
    Ok(())
}
