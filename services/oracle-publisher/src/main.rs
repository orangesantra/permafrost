//! Entry point. Loads configuration and reports what it would publish.
//!
//! The signing and submission stages land in the next increments; until then
//! this validates the config and the CoinGecko wiring, which is the part that
//! fails for boring reasons.

use std::process::ExitCode;

use oracle_publisher::{coingecko, config, sanity};

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "oracle_publisher=info".into()),
        )
        .init();

    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // The chain of `source`s carries the detail; print all of it,
            // because "parsing feeds.toml failed" alone is not actionable.
            tracing::error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> anyhow::Result<()> {
    let feeds_path = std::env::var("FEEDS_CONFIG")
        .unwrap_or_else(|_| "services/oracle-publisher/feeds.toml".into());
    let feeds = config::load_feeds(&feeds_path)?;
    tracing::info!("loaded {} feeds from {feeds_path}", feeds.len());
    for feed in &feeds {
        tracing::info!(
            "  {feed}  feed_id={}  slug={}",
            hex_prefix(&feed.feed_id()),
            feed.slug()
        );
    }

    let client = coingecko::Client::from_env()?;
    tracing::info!("coingecko: {}", client.describe());

    // One pass over every feed, so a misconfigured mint or a plan/host mismatch
    // surfaces now rather than inside the publish loop.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    let mut failures = 0;
    for feed in &feeds {
        match client.quote(feed).await {
            Err(e) => {
                failures += 1;
                tracing::error!("{feed}: {e}");
            }
            Ok(quote) => {
                // `source_ts` is absent on the on-chain endpoint, so the read
                // time stands in for it.
                let source_ts = quote.source_ts.unwrap_or(now);
                let liquidity = match feed.min_liquidity_usd {
                    None => None,
                    Some(_) => match client.token_liquidity_usd(feed.source_key()).await {
                        Ok(usd) => Some(usd),
                        Err(e) => {
                            tracing::warn!("{feed}: liquidity unavailable: {e}");
                            None
                        }
                    },
                };
                let obs = sanity::Observation {
                    mantissa: quote.mantissa,
                    expo: quote.expo,
                    source_ts,
                    liquidity_usd: liquidity,
                };
                let (verdict, _) = sanity::check(
                    &obs,
                    &sanity::LastPublished::default(),
                    &sanity::PendingMove::default(),
                    feed.min_liquidity_usd,
                    feed.max_deviation_pct,
                    now,
                );
                tracing::info!(
                    "{feed}: raw={} -> ({}, {})  age={}s  liquidity={}  {}",
                    quote.raw,
                    quote.mantissa,
                    quote.expo,
                    now - source_ts,
                    liquidity.map_or("n/a".into(), |u| format!("${u}")),
                    match verdict {
                        sanity::Verdict::Publish => "WOULD PUBLISH".to_string(),
                        sanity::Verdict::Skip(r) => format!("SKIP: {r}"),
                    }
                );
            }
        }
    }
    if failures > 0 {
        anyhow::bail!("{failures} of {} feeds failed to fetch", feeds.len());
    }
    Ok(())
}

fn hex_prefix(bytes: &[u8; 32]) -> String {
    bytes[..6].iter().map(|b| format!("{b:02x}")).collect()
}
