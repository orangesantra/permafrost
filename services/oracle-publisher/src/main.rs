//! Permafrost oracle publisher.
//!
//! ```text
//! oracle-publisher plan                       feed addresses and key0; sends nothing
//! oracle-publisher init-feeds                 create any feed that does not exist
//! oracle-publisher run [--once]               fetch, sign and submit on a loop
//! oracle-publisher serve                      read-only HTTP view of the attestations
//!
//! oracle-publisher vault address <label> <feed> <owner> <usd/day>
//! oracle-publisher vault show    <label> <feed> <owner> <usd/day>
//! oracle-publisher vault open    <label> <feed> <owner> <usd/day>
//! oracle-publisher vault deposit <label> <feed> <owner> <usd/day> <sol>
//! oracle-publisher vault withdraw-pq <label> <feed> <owner> <usd/day> <dest> <sol>
//! oracle-publisher vault withdraw-ed25519 <label> <feed> <owner> <usd/day> <keypair> <sol>
//! oracle-publisher vault lockdown <label> <feed> <owner> <usd/day>
//! ```
//!
//! The vault commands all take the full policy, because the address *is* the
//! policy: label, feed, owner and daily limit together derive it. Passing them
//! every time is deliberate — it means a typo produces "vault does not exist"
//! rather than acting on a different vault.
//!
//! `plan` exists because a feed's address is derived from its *first* key, so
//! every feed is bound to `ORACLE_WOTS_SEED_HEX` permanently. Losing that seed
//! makes the feed unupdatable forever, with no recovery path. Being able to see
//! exactly what will be created, before creating it, is worth a subcommand.

use std::{process::ExitCode, time::Duration};

use anyhow::Context as _;
use oracle_publisher::{
    api, chain, coingecko,
    config::{self, FeedConfig},
    publish::{self, Context, FeedRuntime, Outcome},
    rpc, signer,
    signer::Signer,
    state::Store,
    vault_cli,
};

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "oracle_publisher=info".into()),
        )
        .init();

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("starting the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(dispatch()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // Print the whole `source` chain: "signing failed" alone is not
            // actionable, and these errors nest three deep.
            tracing::error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn dispatch() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("plan");
    let once = args.iter().any(|a| a == "--once");

    let feeds_path = std::env::var("FEEDS_CONFIG")
        .unwrap_or_else(|_| "services/oracle-publisher/feeds.toml".into());
    let feeds = config::load_feeds(&feeds_path)?;
    let ctx = build_context()?;

    tracing::info!(
        "program {}  publisher_id {}  {} feeds from {feeds_path}",
        ctx.program_id,
        short(&ctx.signer.publisher_id()),
        feeds.len()
    );

    match command {
        "plan" => plan(&ctx, &feeds).await,
        "init-feeds" => init_feeds(&ctx, &feeds).await,
        "run" => run(&ctx, &feeds, once).await,
        "serve" => {
            let bind = std::env::var("API_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
            api::serve(ctx, &feeds, &bind).await
        }
        "vault" => {
            // A browser vault's keys come from the user's recovery phrase. With
            // VAULT_WOTS_SEED_HEX set, this CLI signs as that user, so the
            // whole browser path can be exercised on devnet before the
            // frontend exists. pq-wasm/run.sh proves wasm and native produce
            // identical bytes, so signing here is a faithful stand-in.
            let ctx = match std::env::var("VAULT_WOTS_SEED_HEX") {
                Ok(raw) if !raw.trim().is_empty() => {
                    let seed = signer::decode_seed_hex(&raw)
                        .context("VAULT_WOTS_SEED_HEX must be 32 bytes of hex")?;
                    tracing::warn!(
                        "using VAULT_WOTS_SEED_HEX for vault keys, not the publisher seed"
                    );
                    Context {
                        signer: ctx.signer.with_wots_seed(seed),
                        ..ctx
                    }
                }
                _ => ctx,
            };
            vault(&ctx, &args[1..]).await
        }
        other => {
            anyhow::bail!(
                "unknown command {other:?}; expected plan, init-feeds, run, serve or vault"
            )
        }
    }
}

fn build_context() -> anyhow::Result<Context> {
    let rpc_url =
        std::env::var("SOLANA_RPC_URL").unwrap_or_else(|_| "https://api.devnet.solana.com".into());
    if rpc_url.contains("api.devnet.solana.com") {
        // Not fatal, but a per-minute loop across several feeds will meet 429s
        // on the public endpoint, and the resulting failures look like bugs.
        tracing::warn!(
            "SOLANA_RPC_URL is the public devnet endpoint; it will rate-limit a \
             sustained loop. A free Helius or Triton devnet URL avoids this."
        );
    }
    let keypair_path =
        std::env::var("RELAYER_KEYPAIR_PATH").unwrap_or_else(|_| "./keys/relayer.json".into());
    let state_dir =
        std::env::var("PUBLISHER_STATE_DIR").unwrap_or_else(|_| "./publisher-state".into());
    let program_id = chain::parse_pubkey(&std::env::var("PROGRAM_ID")?)?;

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("permafrost-oracle-publisher/0.1")
        .build()?;

    Ok(Context {
        rpc: rpc::Rpc::new(http, rpc_url),
        cg: coingecko::Client::from_env()?,
        signer: Signer::from_env()?,
        store: Store::open(&state_dir)?,
        payer: chain::load_keypair(&keypair_path)?,
        program_id,
    })
}

/// Show what `init-feeds` would create, and the state of anything that exists.
async fn plan(ctx: &Context, feeds: &[FeedConfig]) -> anyhow::Result<()> {
    for feed in feeds {
        let (address, key0) = publish::feed_address(ctx, feed)?;
        match chain::read_feed(&ctx.rpc, &ctx.program_id, &address).await {
            Ok(on_chain) => tracing::info!(
                "{feed}\n    address {address}\n    EXISTS  seq={} price={}e{} published_ts={}",
                on_chain.seq,
                on_chain.price,
                on_chain.expo,
                on_chain.publish_ts
            ),
            Err(chain::Error::Rpc(rpc::Error::NoAccount { .. })) => tracing::info!(
                "{feed}\n    address {address}\n    MISSING  would be created with key0 {}",
                short(&key0)
            ),
            Err(e) => tracing::error!("{feed}\n    address {address}\n    {e}"),
        }
    }
    tracing::info!("`plan` sent no transactions. Run `init-feeds` to create the missing feeds.");
    Ok(())
}

async fn init_feeds(ctx: &Context, feeds: &[FeedConfig]) -> anyhow::Result<()> {
    let publisher_id = ctx.signer.publisher_id();
    let mut created = 0;
    for feed in feeds {
        let feed_id = feed.feed_id();
        let (address, key0) = publish::feed_address(ctx, feed)?;

        // Creating a feed that exists would fail anyway; checking first keeps
        // the command repeatable, which matters when one of five fails.
        match chain::read_feed(&ctx.rpc, &ctx.program_id, &address).await {
            Ok(f) => {
                tracing::info!("{feed}: already exists at {address} (seq {})", f.seq);
                continue;
            }
            Err(chain::Error::Rpc(rpc::Error::NoAccount { .. })) => {}
            Err(e) => return Err(e.into()),
        }

        let (blockhash, _) = ctx.rpc.latest_blockhash().await?;
        let (tx, bytes) = chain::init_feed_tx(
            &ctx.program_id,
            &address,
            &ctx.payer,
            blockhash.parse().unwrap_or_default(),
            &publisher_id,
            &feed_id,
            &key0,
        )?;
        let signature = ctx.rpc.send_transaction(&chain::serialize(&tx)).await?;
        tracing::info!("{feed}: created {address} ({bytes} B) tx {signature}");
        created += 1;
    }
    tracing::info!("init-feeds done: {created} created");
    Ok(())
}

async fn run(ctx: &Context, feeds: &[FeedConfig], once: bool) -> anyhow::Result<()> {
    let interval: u64 = std::env::var("PUBLISH_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60);
    let mut runtimes: Vec<FeedRuntime> = feeds.iter().map(|_| FeedRuntime::default()).collect();

    loop {
        for (feed, runtime) in feeds.iter().zip(runtimes.iter_mut()) {
            match publish::publish_once(ctx, feed, runtime).await {
                Ok(Outcome::Published {
                    seq,
                    tx,
                    bytes,
                    latency_ms,
                }) => tracing::info!(
                    "{feed}: published seq {seq} in {latency_ms}ms ({bytes} B) tx {tx}"
                ),
                Ok(Outcome::Rebroadcast { seq, tx }) => {
                    tracing::warn!("{feed}: rebroadcast pending seq {seq} unchanged, tx {tx}")
                }
                Ok(Outcome::Recovered { seq }) => {
                    tracing::info!("{feed}: seq {seq} had already landed; attestation recorded")
                }
                Ok(Outcome::Skipped(reason)) => tracing::info!("{feed}: skipped — {reason}"),
                Ok(Outcome::Unconfirmed { seq, tx }) => tracing::warn!(
                    "{feed}: seq {seq} not confirmed in time (tx {tx}); \
                     the pending record will be rebroadcast, not re-signed"
                ),
                // Halted is per-feed on purpose: one feed needing attention
                // must not stop the others publishing.
                Ok(Outcome::Halted(why)) => tracing::error!("{feed}: HALTED — {why}"),
                Err(e) => tracing::error!("{feed}: {e}"),
            }
        }
        if once {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
    }
}

/// Dispatch a `vault` subcommand.
///
/// Arguments are positional rather than flagged: this is a reference client for
/// the frontend, and keeping it dependency-free keeps the publisher's build
/// small.
async fn vault(ctx: &Context, args: &[String]) -> anyhow::Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = &args[1.min(args.len())..];
    if rest.len() < 4 {
        anyhow::bail!(
            "usage: vault {sub} <label> <feed> <owner> <usd-per-day> [...]\n\
             the four policy fields derive the address, so all are required"
        );
    }
    let label = &rest[0];
    let feed = chain::parse_pubkey(&rest[1])?;
    let owner = chain::parse_pubkey(&rest[2])?;
    let limit = vault_cli::parse_usd(&rest[3])?;
    let extra = &rest[4..];

    let (address, key0) = vault_cli::address(ctx, label, &feed, &owner, limit)?;

    match sub {
        "address" => {
            println!("{address}");
            println!("  key0 {}", hex_full(&key0));
            Ok(())
        }
        "show" => vault_cli::show(ctx, &address).await,
        "open" => vault_cli::open(ctx, label, &feed, &owner, limit)
            .await
            .map(|_| ()),
        "deposit" => {
            let sol = extra.first().context("expected a SOL amount")?;
            vault_cli::deposit(ctx, &address, vault_cli::parse_sol(sol)?).await
        }
        "withdraw-pq" => {
            let destination =
                chain::parse_pubkey(extra.first().context("expected a destination")?)?;
            let sol = extra.get(1).context("expected a SOL amount")?;
            vault_cli::withdraw_pq(
                ctx,
                label,
                &address,
                &destination,
                vault_cli::parse_sol(sol)?,
            )
            .await
        }
        "withdraw-ed25519" => {
            let keypair = extra.first().context("expected the owner keypair path")?;
            let sol = extra.get(1).context("expected a SOL amount")?;
            vault_cli::withdraw_ed25519(ctx, &address, keypair, vault_cli::parse_sol(sol)?).await
        }
        "lockdown" => vault_cli::lockdown(ctx, label, &address).await,
        other => anyhow::bail!(
            "unknown vault subcommand {other:?}; expected address, show, open, deposit, \
             withdraw-pq, withdraw-ed25519 or lockdown"
        ),
    }
}

fn hex_full(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn short(bytes: &[u8]) -> String {
    bytes[..6].iter().map(|b| format!("{b:02x}")).collect()
}
