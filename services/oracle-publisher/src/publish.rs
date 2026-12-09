//! One pass of the publish loop, per `plan.md` §7.2.
//!
//! The ordering here is the whole safety argument, so it is written out
//! explicitly: resume any pending record *before* fetching, read the chain to
//! learn the key position, check the derived key against the feed (T6), sign,
//! persist, broadcast, confirm, finalise. Every decision that can be made
//! without the network is delegated to [`crate::sanity`] or
//! [`crate::state::classify`], which are pure and tested.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use solana_keypair::Keypair;
use solana_pubkey::Pubkey;

use crate::{
    chain, coingecko,
    config::FeedConfig,
    rpc::{self, Confirmation},
    sanity::{self, LastPublished, PendingMove, Verdict},
    signer::{PriceFields, Signer},
    state::{self, Attestation, PendingUpdate, Resume, SourceInfo, Store},
};

/// How long to wait for `confirmed` before giving up on this pass.
///
/// Giving up is safe: the pending record survives, so the next pass
/// rebroadcasts the same bytes rather than signing again.
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(45);
const CONFIRM_POLL: Duration = Duration::from_millis(1500);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Chain(#[from] chain::Error),
    #[error(transparent)]
    Rpc(#[from] rpc::Error),
    #[error(transparent)]
    Source(#[from] coingecko::Error),
    #[error(transparent)]
    Signing(#[from] crate::signer::Error),
    #[error(transparent)]
    Store(#[from] state::Error),
    #[error("clock is before the unix epoch")]
    Clock,
    #[error(
        "pending record for seq {seq} has a malformed {field}. Rebroadcasting a \
         re-derived payload would send a different signature than the one persisted; \
         inspect the file by hand."
    )]
    MalformedRecord { field: &'static str, seq: u64 },
}

/// What a pass did. Everything except [`Outcome::Halted`] is routine.
#[derive(Debug)]
pub enum Outcome {
    Published {
        seq: u64,
        tx: String,
        bytes: usize,
        latency_ms: u128,
    },
    /// A pending record was rebroadcast; nothing new was signed.
    Rebroadcast {
        seq: u64,
        tx: String,
    },
    /// A pending record had already landed; it was recorded and cleared.
    Recovered {
        seq: u64,
    },
    Skipped(sanity::SkipReason),
    /// The transaction was signed and persisted but not confirmed in time. The
    /// record stays, so the next pass rebroadcasts it.
    Unconfirmed {
        seq: u64,
        tx: String,
    },
    /// Needs a human. The feed is left alone.
    Halted(String),
}

/// Per-feed state that only matters while the process is running.
///
/// Nothing here is required for safety — the key position comes from the chain
/// and the write-ahead record is on disk. This is only what the deviation rule
/// needs to remember between passes.
#[derive(Debug, Default)]
pub struct FeedRuntime {
    pub last: LastPublished,
    pub pending_move: PendingMove,
}

pub struct Context {
    pub rpc: rpc::Rpc,
    pub cg: coingecko::Client,
    pub signer: Signer,
    pub store: Store,
    pub payer: Keypair,
    pub program_id: Pubkey,
}

fn now_unix() -> Result<i64, Error> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Clock)?
        .as_secs() as i64)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The feed address for a config entry, derived from the publisher's own key0.
pub fn feed_address(ctx: &Context, feed: &FeedConfig) -> Result<(Pubkey, [u8; 41]), Error> {
    let feed_id = feed.feed_id();
    let key0 = ctx.signer.verifying_key_at(&feed_id, 0)?;
    let (address, _) =
        chain::feed_address(&ctx.program_id, &ctx.signer.publisher_id(), &feed_id, &key0);
    Ok((address, key0))
}

/// Run one pass for one feed.
pub async fn publish_once(
    ctx: &Context,
    feed: &FeedConfig,
    runtime: &mut FeedRuntime,
) -> Result<Outcome, Error> {
    let started = Instant::now();
    let slug = feed.slug();
    let feed_id = feed.feed_id();
    let (address, _) = feed_address(ctx, feed)?;

    // Step 4 first, because every later decision depends on the key position
    // and on whether a pending record already landed.
    let on_chain = chain::read_feed(&ctx.rpc, &ctx.program_id, &address).await?;

    // Step 1: resume before doing any new work.
    match state::classify(ctx.store.read_pending(&slug)?, on_chain.seq) {
        Resume::Fresh => {}
        Resume::Rebroadcast(p) => {
            let tx = rebroadcast(ctx, &address, &p).await?;
            return Ok(Outcome::Rebroadcast { seq: p.seq, tx });
        }
        Resume::AlreadyLanded(p) => {
            // It landed while we were not watching. Record it so the
            // attestation is not lost, then let the next pass do new work.
            let attestation = attestation_from(ctx, &p, "recovered-before-confirmation");
            ctx.store.finalize(&slug, &attestation)?;
            runtime.last = LastPublished {
                price: Some((p.price, p.expo)),
                source_ts: p.source_ts,
            };
            return Ok(Outcome::Recovered { seq: p.seq });
        }
        Resume::Inconsistent {
            pending_seq,
            on_chain_seq,
        } => {
            return Ok(Outcome::Halted(format!(
                "pending record is at seq {pending_seq} but the feed is at {on_chain_seq}. \
                 The record may belong to a different seed or feed. Refusing to sign: \
                 inspect publisher-state/pending/{slug}.json by hand."
            )));
        }
    }

    // On the first pass the chain is the source of truth for what was last
    // published, so the deviation check survives a restart.
    if runtime.last.price.is_none() && on_chain.seq > 0 {
        runtime.last = LastPublished {
            price: Some((on_chain.price, on_chain.expo)),
            source_ts: on_chain.source_ts,
        };
    }

    // Step 2: fetch.
    let quote = ctx.cg.quote(feed).await?;
    let now = now_unix()?;
    // The on-chain endpoint reports no timestamp, so the read time stands in.
    // Note what that means: for those feeds the signed `source_ts` is when *we
    // fetched*, not when the price was formed, and the signed message cannot
    // distinguish the two cases. See docs/decisions.md D15.
    let source_ts = quote.source_ts.unwrap_or(now);
    let liquidity = match feed.min_liquidity_usd {
        None => None,
        Some(_) => match ctx.cg.token_liquidity_usd(feed.source_key()).await {
            Ok(usd) => Some(usd),
            // Leave it as None: the floor check then refuses, rather than
            // publishing a long-tail price with no liquidity evidence.
            Err(e) => {
                tracing::warn!("{feed}: liquidity unavailable: {e}");
                None
            }
        },
    };

    // Step 3: sanity checks.
    let observation = sanity::Observation {
        mantissa: quote.mantissa,
        expo: quote.expo,
        source_ts,
        liquidity_usd: liquidity,
    };
    let (verdict, pending_move) = sanity::check(
        &observation,
        &runtime.last,
        &runtime.pending_move,
        feed.min_liquidity_usd,
        feed.max_deviation_pct,
        now,
    );
    runtime.pending_move = pending_move;
    if let Verdict::Skip(reason) = verdict {
        return Ok(Outcome::Skipped(reason));
    }

    // Steps 5 and 6: derive, check against the feed, sign.
    let fields = PriceFields {
        price: quote.mantissa,
        expo: quote.expo,
        liquidity_usd: liquidity.unwrap_or(0),
        source_ts,
        publish_ts: now,
    };
    let signed = ctx.signer.sign_price_update(
        &ctx.program_id.to_bytes(),
        &address.to_bytes(),
        &feed_id,
        on_chain.seq,
        fields,
        &on_chain.current_key,
    )?;

    // Step 7: write-ahead, before anything is broadcast.
    let record = PendingUpdate {
        feed: address.to_string(),
        feed_label: feed.label.clone(),
        seq: on_chain.seq,
        price: fields.price,
        expo: fields.expo,
        liquidity_usd: fields.liquidity_usd,
        source_ts,
        publish_ts: now,
        next_key_hex: hex(&signed.next_key),
        wots_sig_hex: hex(&signed.wots_signature),
        mldsa_sig_hex: hex(&signed.mldsa_signature),
        payload_hex: hex(&signed.payload),
        coingecko: SourceInfo {
            endpoint: endpoint_of(feed),
            raw_price: quote.raw.clone(),
            last_updated_at: quote.source_ts,
        },
        signed_at: now,
    };
    ctx.store.write_pending(&slug, &record)?;

    // Step 8: submit and confirm.
    let (tx, bytes) = chain::update_price_tx(
        &ctx.program_id,
        &address,
        &ctx.payer,
        parse_blockhash(&ctx.rpc).await?,
        record.seq,
        record.price,
        record.expo,
        record.liquidity_usd,
        record.source_ts,
        record.publish_ts,
        &signed.next_key,
        &signed.wots_signature,
    )?;
    let signature = ctx.rpc.send_transaction(&chain::serialize(&tx)).await?;

    match await_confirmation(&ctx.rpc, &signature).await? {
        None => Ok(Outcome::Unconfirmed {
            seq: record.seq,
            tx: signature,
        }),
        Some(Err(e)) => {
            // The transaction landed and failed. The key position is spent
            // either way, so the record must go: the chain will have advanced
            // only if it succeeded, and if it failed the next pass re-reads
            // `seq` and signs the same position with a fresh price. Keeping the
            // record would make the next pass rebroadcast a known failure.
            ctx.store.finalize(
                &slug,
                &attestation_from(ctx, &record, &format!("failed: {e}")),
            )?;
            Ok(Outcome::Halted(format!(
                "transaction {signature} landed but failed on-chain: {e}"
            )))
        }
        Some(Ok(())) => {
            // Step 9: finalise.
            ctx.store
                .finalize(&slug, &attestation_from(ctx, &record, &signature))?;
            runtime.last = LastPublished {
                price: Some((record.price, record.expo)),
                source_ts: record.source_ts,
            };
            Ok(Outcome::Published {
                seq: record.seq,
                tx: signature,
                bytes,
                latency_ms: started.elapsed().as_millis(),
            })
        }
    }
}

/// Rebroadcast a pending record's exact payload with a fresh blockhash.
///
/// Nothing is re-signed. The Winternitz signature is reused verbatim, which is
/// the only safe way to retry a one-time key.
async fn rebroadcast(ctx: &Context, address: &Pubkey, p: &PendingUpdate) -> Result<String, Error> {
    let next_key = decode_array::<41>(&p.next_key_hex).ok_or_else(|| Error::MalformedRecord {
        field: "next_key_hex",
        seq: p.seq,
    })?;
    let signature = decode_array::<849>(&p.wots_sig_hex).ok_or_else(|| Error::MalformedRecord {
        field: "wots_sig_hex",
        seq: p.seq,
    })?;
    let (tx, _) = chain::update_price_tx(
        &ctx.program_id,
        address,
        &ctx.payer,
        parse_blockhash(&ctx.rpc).await?,
        p.seq,
        p.price,
        p.expo,
        p.liquidity_usd,
        p.source_ts,
        p.publish_ts,
        &next_key,
        &signature,
    )?;
    Ok(ctx.rpc.send_transaction(&chain::serialize(&tx)).await?)
}

async fn parse_blockhash(rpc: &rpc::Rpc) -> Result<solana_hash::Hash, Error> {
    let (blockhash, _) = rpc.latest_blockhash().await?;
    Ok(blockhash
        .parse()
        .unwrap_or_else(|_| solana_hash::Hash::default()))
}

/// `Ok(None)` on timeout, `Ok(Some(Err))` if it landed and failed.
async fn await_confirmation(
    rpc: &rpc::Rpc,
    signature: &str,
) -> Result<Option<Result<(), String>>, Error> {
    let deadline = Instant::now() + CONFIRM_TIMEOUT;
    while Instant::now() < deadline {
        match rpc.confirmation(signature).await? {
            Confirmation::Unknown => {}
            Confirmation::Landed { status, err } => {
                if let Some(e) = err {
                    return Ok(Some(Err(e)));
                }
                if status == "confirmed" || status == "finalized" {
                    return Ok(Some(Ok(())));
                }
            }
        }
        tokio::time::sleep(CONFIRM_POLL).await;
    }
    Ok(None)
}

fn attestation_from(ctx: &Context, p: &PendingUpdate, tx_signature: &str) -> Attestation {
    Attestation {
        feed: p.feed.clone(),
        feed_label: p.feed_label.clone(),
        seq: p.seq,
        payload_hex: p.payload_hex.clone(),
        mldsa_pubkey_hex: hex(ctx.signer.mldsa_pubkey()),
        mldsa_sig_hex: p.mldsa_sig_hex.clone(),
        wots_sig_hex: p.wots_sig_hex.clone(),
        tx_signature: tx_signature.to_string(),
        coingecko: p.coingecko.clone(),
        price: p.price,
        expo: p.expo,
        publish_ts: p.publish_ts,
    }
}

fn endpoint_of(feed: &FeedConfig) -> String {
    match feed.source {
        crate::config::Source::SimplePrice => "/simple/price".into(),
        crate::config::Source::OnchainToken => {
            format!(
                "/onchain/simple/networks/solana/token_price/{}",
                feed.source_key()
            )
        }
    }
}

/// Hex of exactly `N` bytes, or `None`.
///
/// Fallible on purpose. Zero-padding a short field would rebroadcast a
/// *different* signature than the one that was persisted, which defeats the
/// point of the record; and a rebroadcast loop retrying a silently corrupted
/// payload would never make progress. A malformed record is a halt.
fn decode_array<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn q1_hex_round_trips_a_signature_sized_array() {
        let original = [0xA5u8; 849];
        assert_eq!(decode_array::<849>(&hex(&original)), Some(original));
        let key = [0x5Au8; 41];
        assert_eq!(decode_array::<41>(&hex(&key)), Some(key));

        // Short, long and non-hex all fail rather than zero-padding.
        assert_eq!(decode_array::<41>(&hex(&original)), None);
        assert_eq!(decode_array::<41>("ab"), None);
        assert_eq!(decode_array::<2>("zzzz"), None);
    }

    #[test]
    fn q2_endpoint_strings_name_the_source_used() {
        // These land in the attestation, so a verifier can re-fetch and compare.
        let simple = FeedConfig {
            label: "SOL/USD".into(),
            source: crate::config::Source::SimplePrice,
            coingecko_id: Some("solana".into()),
            mint: None,
            min_liquidity_usd: None,
            max_deviation_pct: 25,
        };
        assert_eq!(endpoint_of(&simple), "/simple/price");

        let onchain = FeedConfig {
            label: "SPCX/USD".into(),
            source: crate::config::Source::OnchainToken,
            coingecko_id: None,
            mint: Some("SPCX".into()),
            min_liquidity_usd: Some(250_000),
            max_deviation_pct: 25,
        };
        assert!(endpoint_of(&onchain).ends_with("/token_price/SPCX"));
    }
}
