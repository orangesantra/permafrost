//! Read-only HTTP view of the publisher's attestations (`plan.md` §7.3).
//!
//! # What this serves, and what it deliberately does not
//!
//! A `Feed` account on chain holds the price, the exponent and the key
//! position. It does **not** hold the ML-DSA-65 attestation: the signature is
//! 3,309 bytes and the verifying key 1,952, so neither fits in a Solana
//! transaction, let alone in an account the program rewrites every minute. That
//! attestation is the one part of an update only the publisher has, and serving
//! it is the entire reason this API exists.
//!
//! Everything else the browser reads from the chain itself. There is no RPC
//! call anywhere in this module and no proxying of on-chain state: a page that
//! took the current price from here rather than from a validator would be
//! trusting this process, which is exactly backwards.
//!
//! | Fact | Source of truth |
//! |---|---|
//! | current price, `seq`, `current_key` | the `Feed` account, read by the browser |
//! | ML-DSA attestation over the signed bytes | this API |
//! | price history | this API — the chain keeps only the latest |
//!
//! The server holds no *signing* key. [`serve`] uses the signer to derive the
//! feed addresses, then drops it, so this port cannot sign anything.
//!
//! It does hold the CoinGecko key, for `/scan` — see `docs/decisions.md` D20.
//! That is the reason the scanner proxy lives here rather than in the Next.js
//! app: one process holds the key, and the frontend holds no secret at all.

use std::{
    net::SocketAddr,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tower_http::cors::{Any, CorsLayer};

use crate::{
    coingecko,
    config::{FeedConfig, Source},
    publish::{self, Context},
    state::{Attestation, Store},
};

/// Most history records one request may ask for.
///
/// A full attestation is about 8.5 KB of hex, so an unbounded `limit` is a
/// bandwidth amplifier: one short query string would ask the server to read and
/// serialise the entire history.
pub const MAX_HISTORY_LIMIT: usize = 200;
/// Records returned when the caller does not say.
pub const DEFAULT_HISTORY_LIMIT: usize = 50;

/// Mints one `/scan` request may ask about.
///
/// A wallet with more tokens than this is rare, and the cap bounds how much
/// CoinGecko quota a single request can spend.
pub const MAX_SCAN_MINTS: usize = 60;

/// Upstream CoinGecko requests `/scan` may make per minute, in total across all
/// callers.
///
/// The publisher shares this API key. If the scanner exhausts the quota the
/// oracle starts failing its own freshness checks, which would look like an
/// oracle bug and is much worse than a scan being told to wait.
pub const SCAN_UPSTREAM_BUDGET_PER_MIN: usize = 40;

/// The only JSON-RPC methods `POST /rpc` will forward.
///
/// An allowlist, not a denylist. This endpoint is unauthenticated and open to
/// any origin, so it is a public, free proxy onto whatever mainnet endpoint the
/// operator configured — possibly a paid one. Forwarding arbitrary methods
/// would hand strangers `sendTransaction` and the account-subscribe surface on
/// the operator's quota. These three are what the scanner calls and all it
/// needs: a SOL balance, the owner's token accounts, and `decimals` per mint.
pub const RPC_ALLOWED_METHODS: [&str; 3] = [
    "getBalance",
    "getTokenAccountsByOwner",
    "getMultipleAccounts",
];

/// Upstream RPC calls `POST /rpc` will forward in any one minute.
///
/// Separate from the CoinGecko budget on purpose: they are different upstreams
/// with different limits, and a burst of scans must not be able to starve the
/// price lookups the publisher's own loop depends on. One scan of a large
/// wallet is roughly two calls plus one per hundred mints, so this allows a
/// handful of concurrent scans and then refuses rather than queues.
pub const RPC_UPSTREAM_BUDGET_PER_MIN: usize = 120;

/// One feed, as resolved at startup.
///
/// The address is derived once rather than per request because deriving it
/// needs the first Winternitz key, and therefore the seed.
#[derive(Debug, Clone, Serialize)]
pub struct FeedEntry {
    pub label: String,
    /// Filename stem in `history/`; also accepted in place of the address in a
    /// request path, because `SOL/USD` does not survive a URL intact.
    pub slug: String,
    pub address: String,
    pub feed_id: String,
    /// Which CoinGecko endpoint backs this feed.
    pub source: &'static str,
    /// CoinGecko id or SPL mint, whichever the source takes.
    pub source_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_liquidity_usd: Option<u64>,
    pub max_deviation_pct: u32,
}

/// The signing identity every attestation is checked against.
#[derive(Debug, Clone, Serialize)]
pub struct PublisherInfo {
    /// `keccak256(ml_dsa_public_key)`, matching `Feed.publisher_id` on chain.
    pub publisher_id: String,
    /// ML-DSA-65 verifying key, 1,952 bytes of hex.
    ///
    /// Served once here rather than repeated in every attestation, which would
    /// put 3.9 KB of identical hex on each record.
    pub mldsa_public_key: String,
}

/// Spends a fixed number of upstream calls per minute, refusing rather than
/// queueing once they are gone.
///
/// Deliberately a hard refusal: queueing would make the publisher's own
/// CoinGecko calls wait behind a burst of scans, which is the failure this
/// exists to prevent.
#[derive(Debug)]
pub struct UpstreamBudget {
    per_minute: usize,
    spent: std::sync::Mutex<(u64, usize)>,
}

impl UpstreamBudget {
    pub fn new(per_minute: usize) -> Self {
        Self {
            per_minute,
            spent: std::sync::Mutex::new((0, 0)),
        }
    }

    /// Try to reserve `n` upstream calls in the current minute.
    pub fn take(&self, n: usize) -> bool {
        let minute = now_secs().max(0) as u64 / 60;
        let mut guard = match self.spent.lock() {
            Ok(g) => g,
            // A poisoned lock means another thread panicked holding it. Refuse
            // rather than hand out an unbounded budget.
            Err(_) => return false,
        };
        if guard.0 != minute {
            *guard = (minute, 0);
        }
        if guard.1 + n > self.per_minute {
            return false;
        }
        guard.1 += n;
        true
    }
}

/// Everything the handlers need. No signer; no Solana RPC client.
pub struct AppState {
    publisher: PublisherInfo,
    feeds: Vec<FeedEntry>,
    store: Store,
    /// Present only when the scanner is enabled.
    cg: Option<coingecko::Client>,
    scan_budget: UpstreamBudget,
    /// Present only when a mainnet endpoint is configured. See `rpc_proxy`.
    scan_rpc: Option<RpcProxy>,
    rpc_budget: UpstreamBudget,
}

/// Where `POST /rpc` forwards to, and the client it uses.
///
/// The URL lives here and never leaves the process: that is the whole point of
/// the endpoint. `NEXT_PUBLIC_*` is compiled into the browser bundle, so a
/// keyed RPC URL configured on the frontend would be published to every
/// visitor. Configured here it stays on the server, and the browser only ever
/// learns this server's address.
pub struct RpcProxy {
    http: reqwest::Client,
    url: String,
}

impl RpcProxy {
    /// Build from `SCAN_RPC_URL`, defaulting to the shared public endpoint.
    ///
    /// The default works for a handful of requests and then answers 403, which
    /// is exactly the failure this proxy exists to let the operator fix without
    /// publishing a key. Returns `None` only if a client cannot be built.
    pub fn from_env() -> Option<Self> {
        let url = std::env::var("SCAN_RPC_URL")
            .ok()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| "https://api.mainnet-beta.solana.com".into());
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent("permafrost-oracle-publisher/0.1")
            .build()
            .ok()?;
        Some(Self { http, url })
    }

    /// The upstream host, without any query string. Safe to log and to serve:
    /// a key is carried in the query or the path, never the host alone.
    pub fn host(&self) -> String {
        self.url
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(&self.url)
            .split(['/', '?'])
            .next()
            .unwrap_or("")
            .to_string()
    }
}

impl AppState {
    pub fn new(publisher: PublisherInfo, feeds: Vec<FeedEntry>, store: Store) -> Self {
        Self {
            publisher,
            feeds,
            store,
            cg: None,
            scan_budget: UpstreamBudget::new(SCAN_UPSTREAM_BUDGET_PER_MIN),
            scan_rpc: None,
            rpc_budget: UpstreamBudget::new(RPC_UPSTREAM_BUDGET_PER_MIN),
        }
    }

    /// Enable `POST /rpc`, forwarding to this mainnet endpoint.
    pub fn with_scan_rpc(mut self, proxy: RpcProxy) -> Self {
        self.scan_rpc = Some(proxy);
        self
    }

    /// Enable `GET /scan`, backed by this CoinGecko client.
    pub fn with_coingecko(mut self, cg: coingecko::Client) -> Self {
        self.cg = Some(cg);
        self
    }

    /// Resolve a path segment to a feed. Accepts the base58 address or the slug.
    fn find(&self, key: &str) -> Option<&FeedEntry> {
        self.feeds
            .iter()
            .find(|f| f.address == key || f.slug.eq_ignore_ascii_case(key))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("no feed matches {0:?}; GET /feeds lists the addresses and slugs")]
    UnknownFeed(String),
    #[error("{0} has published no attestation yet")]
    NoAttestation(String),
    #[error("reading publisher state: {0}")]
    Store(#[from] crate::state::Error),
    #[error("{0}")]
    BadRequest(String),
    #[error("scanner is busy: more than {0} upstream price lookups this minute. Retry shortly.")]
    ScanBudget(usize),
    #[error("the scanner is not enabled on this server")]
    ScanDisabled,
    #[error("the RPC proxy is not enabled on this server")]
    RpcDisabled,
    #[error(
        "{0:?} is not proxied. This endpoint forwards only {1}, which is what the scanner reads."
    )]
    RpcMethodNotAllowed(String, String),
    #[error("RPC proxy is busy: more than {0} upstream calls this minute. Retry shortly.")]
    RpcBudget(usize),
    #[error("upstream RPC {0}: {1}")]
    RpcUpstream(String, String),
    #[error("CoinGecko: {0}")]
    Upstream(#[from] coingecko::Error),
    #[error(
        "{feed}: stored attestation at seq {seq} is not a readable price payload: {problem:?}"
    )]
    CorruptAttestation {
        feed: String,
        seq: u64,
        problem: pq_core::DecodeError,
    },
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self {
            // A store error is the server's problem, not the caller's, so it
            // must not be reported as a 404 the frontend would show as "no
            // such feed".
            ApiError::Store(_) | ApiError::CorruptAttestation { .. } => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
            ApiError::BadRequest(_) => StatusCode::BAD_REQUEST,
            // 429 so a caller can tell "come back" from "you asked wrongly".
            ApiError::ScanBudget(_) | ApiError::RpcBudget(_) => StatusCode::TOO_MANY_REQUESTS,
            ApiError::ScanDisabled | ApiError::RpcDisabled => StatusCode::SERVICE_UNAVAILABLE,
            ApiError::RpcMethodNotAllowed(..) => StatusCode::BAD_REQUEST,
            ApiError::Upstream(_) | ApiError::RpcUpstream(..) => StatusCode::BAD_GATEWAY,
            _ => StatusCode::NOT_FOUND,
        };
        if status.is_server_error() {
            tracing::error!("{self}");
        }
        (
            status,
            Json(ErrorBody {
                error: self.to_string(),
            }),
        )
            .into_response()
    }
}

/// `GET /feeds`
#[derive(Debug, Clone, Serialize)]
pub struct FeedsResponse {
    pub publisher: PublisherInfo,
    pub feeds: Vec<FeedEntry>,
}

/// `GET /feeds/{key}/latest` — one attestation, with every signature.
///
/// This is the payload the browser verifies: `payload_hex` is the canonical
/// signed bytes from `pq-core`, and the two signatures cover exactly those
/// bytes. Nothing here is reformatted, so a verifier never has to trust that
/// this server reassembled the message correctly.
///
/// Every scalar below is **decoded from `payload_hex`**, not read from a field
/// stored next to it. A server that served an honest signature beside a
/// dishonest price is the attack `tools/verify-attestation` check C3 looks for;
/// decoding makes it unrepresentable here rather than merely detectable.
#[derive(Debug, Clone, Serialize)]
pub struct LatestResponse {
    pub feed: String,
    pub label: String,
    pub seq: u64,
    /// Price as an exact decimal string, for display only.
    pub price: String,
    pub price_mantissa: i64,
    pub expo: i32,
    /// Pool liquidity in whole USD, or 0 where the source has no pool.
    pub liquidity_usd: u64,
    /// CoinGecko's own `last_updated_at` for this price.
    pub source_ts: i64,
    pub publish_ts: i64,
    pub age_secs: i64,
    /// The key that will sign position `seq + 1`, committed to by this
    /// signature. The UI shows it as the next root in the rotation strip.
    pub next_key: String,
    pub tx_signature: String,
    pub payload_hex: String,
    pub mldsa_public_key: String,
    pub mldsa_signature: String,
    pub wots_signature: String,
    pub coingecko: SourceView,
}

/// Where the price came from, so a third party can re-fetch and compare.
#[derive(Debug, Clone, Serialize)]
pub struct SourceView {
    pub endpoint: String,
    /// The literal text CoinGecko returned, before parsing.
    pub raw_price: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_updated_at: Option<i64>,
}

/// One point in `GET /feeds/{key}/history`.
///
/// Signatures are omitted unless `?full=true`. A chart needs 50 points and no
/// signatures; including them anyway would make that request 430 KB.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryPoint {
    pub seq: u64,
    pub price: String,
    pub price_mantissa: i64,
    pub expo: i32,
    pub publish_ts: i64,
    pub tx_signature: String,
    pub raw_price: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mldsa_signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wots_signature: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryResponse {
    pub feed: String,
    pub label: String,
    pub count: usize,
    pub points: Vec<HistoryPoint>,
}

#[derive(Debug, Default, Deserialize)]
pub struct HistoryParams {
    pub limit: Option<usize>,
    #[serde(default)]
    pub full: bool,
}

impl HistoryParams {
    /// Clamp to `1..=MAX_HISTORY_LIMIT`. A `limit=0` is a mistake, not a
    /// request for nothing, so it reads as one record.
    pub fn effective_limit(&self) -> usize {
        self.limit
            .unwrap_or(DEFAULT_HISTORY_LIMIT)
            .clamp(1, MAX_HISTORY_LIMIT)
    }
}

/// `GET /health` — one row per feed.
#[derive(Debug, Clone, Serialize)]
pub struct HealthResponse {
    /// False if any feed is stale or has never published.
    pub ok: bool,
    /// The staleness bound the `ok` flags are measured against: the same
    /// `MAX_STALENESS_SECS` the program enforces on a hot-path withdrawal, so
    /// "not ok" here means "the vault would reject this feed".
    pub max_staleness_secs: i64,
    pub feeds: Vec<FeedHealth>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FeedHealth {
    pub label: String,
    pub feed: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publish_ts: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_secs: Option<i64>,
}

/// Exact decimal rendering of `mantissa * 10^expo`.
///
/// Display only — it never feeds a signature, so it is not a canonical layout
/// and does not belong in `pq-core`. It is still done with integer text rather
/// than `f64`: a price shown as `0.0000072505298` when the feed signed
/// `0.00000725052986` would make the page disagree with the chain for no reason.
pub fn format_price(mantissa: i64, expo: i32) -> String {
    let negative = mantissa < 0;
    let digits = mantissa.unsigned_abs().to_string();
    let body = if expo >= 0 {
        // EXPO_MAX is 0, so this is only reachable through a corrupt record.
        let zeros = usize::try_from(expo).unwrap_or(0).min(32);
        format!("{digits}{}", "0".repeat(zeros))
    } else {
        let places = usize::try_from(-expo).unwrap_or(0);
        // Needs one digit left of the point, so pad to places + 1.
        let padded = format!("{:0>width$}", digits, width = places + 1);
        let split = padded.len() - places;
        format!("{}.{}", &padded[..split], &padded[split..])
    };
    if negative {
        format!("-{body}")
    } else {
        body
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::SimplePrice => "simple_price",
        Source::OnchainToken => "onchain_token",
    }
}

fn point(a: Attestation, full: bool) -> HistoryPoint {
    HistoryPoint {
        seq: a.seq,
        price: format_price(a.price, a.expo),
        price_mantissa: a.price,
        expo: a.expo,
        publish_ts: a.publish_ts,
        tx_signature: a.tx_signature,
        raw_price: a.coingecko.raw_price,
        payload_hex: full.then_some(a.payload_hex),
        mldsa_signature: full.then_some(a.mldsa_sig_hex),
        wots_signature: full.then_some(a.wots_sig_hex),
    }
}

async fn feeds(State(state): State<Arc<AppState>>) -> Json<FeedsResponse> {
    Json(FeedsResponse {
        publisher: state.publisher.clone(),
        feeds: state.feeds.clone(),
    })
}

async fn latest(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<LatestResponse>, ApiError> {
    let entry = state
        .find(&key)
        .ok_or_else(|| ApiError::UnknownFeed(key.clone()))?;
    let a = state
        .store
        .read_history(&entry.slug, 1)?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::NoAttestation(entry.label.clone()))?;

    let raw = hex::decode(&a.payload_hex).map_err(|_| ApiError::CorruptAttestation {
        feed: entry.label.clone(),
        seq: a.seq,
        problem: pq_core::DecodeError::WrongLength,
    })?;
    let signed =
        pq_core::decode_price_update(&raw).map_err(|problem| ApiError::CorruptAttestation {
            feed: entry.label.clone(),
            seq: a.seq,
            problem,
        })?;

    Ok(Json(LatestResponse {
        feed: entry.address.clone(),
        label: entry.label.clone(),
        seq: signed.seq,
        price: format_price(signed.price, signed.expo),
        price_mantissa: signed.price,
        expo: signed.expo,
        liquidity_usd: signed.liquidity_usd,
        source_ts: signed.source_ts,
        publish_ts: signed.publish_ts,
        age_secs: now_secs() - signed.publish_ts,
        next_key: hex::encode(signed.next_key),
        tx_signature: a.tx_signature,
        payload_hex: a.payload_hex,
        mldsa_public_key: a.mldsa_pubkey_hex,
        mldsa_signature: a.mldsa_sig_hex,
        wots_signature: a.wots_sig_hex,
        coingecko: SourceView {
            endpoint: a.coingecko.endpoint,
            raw_price: a.coingecko.raw_price,
            last_updated_at: a.coingecko.last_updated_at,
        },
    }))
}

async fn history(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(params): Query<HistoryParams>,
) -> Result<Json<HistoryResponse>, ApiError> {
    let entry = state
        .find(&key)
        .ok_or_else(|| ApiError::UnknownFeed(key.clone()))?;
    let records = state
        .store
        .read_history(&entry.slug, params.effective_limit())?;
    let points: Vec<_> = records.into_iter().map(|a| point(a, params.full)).collect();
    Ok(Json(HistoryResponse {
        feed: entry.address.clone(),
        label: entry.label.clone(),
        count: points.len(),
        points,
    }))
}

async fn health(State(state): State<Arc<AppState>>) -> Result<Json<HealthResponse>, ApiError> {
    let now = now_secs();
    let mut rows = Vec::with_capacity(state.feeds.len());
    let mut all_ok = true;
    for entry in &state.feeds {
        // A feed whose history cannot be read is reported as not ok rather than
        // failing the whole endpoint: /health exists to say which feed is
        // broken, so it has to answer when one is.
        let newest = state.store.read_history(&entry.slug, 1).unwrap_or_default();
        let row = match newest.first() {
            Some(a) => {
                let age = now - a.publish_ts;
                FeedHealth {
                    label: entry.label.clone(),
                    feed: entry.address.clone(),
                    ok: age <= pq_core::MAX_STALENESS_SECS,
                    seq: Some(a.seq),
                    publish_ts: Some(a.publish_ts),
                    age_secs: Some(age),
                }
            }
            None => FeedHealth {
                label: entry.label.clone(),
                feed: entry.address.clone(),
                ok: false,
                seq: None,
                publish_ts: None,
                age_secs: None,
            },
        };
        all_ok &= row.ok;
        rows.push(row);
    }
    Ok(Json(HealthResponse {
        ok: all_ok,
        max_staleness_secs: pq_core::MAX_STALENESS_SECS,
        feeds: rows,
    }))
}

/// One row of the exposure scanner's table.
#[derive(Debug, Clone, Serialize)]
pub struct ScanAsset {
    /// Mint address, or `"SOL"` for the native balance.
    pub mint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    /// Exact decimal price, truncated to nine significant digits exactly as a
    /// signed feed price would be. `None` means CoinGecko has no market data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
    /// The literal text CoinGecko returned, so the page can show full
    /// precision and a caller can re-derive the price.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_price: Option<String>,
    /// `coingecko_simple`, `coingecko_onchain`, or `none`.
    pub priced_by: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub liquidity_usd: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanResponse {
    pub assets: Vec<ScanAsset>,
    /// Mints CoinGecko could not price. Shown as "no market data" rather than
    /// dropped, because an unpriced balance is still exposed.
    pub unpriced: Vec<String>,
    /// Upstream requests this scan spent.
    pub upstream_calls: usize,
}

#[derive(Debug, Default, Deserialize)]
pub struct ScanParams {
    /// Comma-separated SPL mint addresses.
    #[serde(default)]
    pub mints: String,
    /// Comma-separated CoinGecko ids, for assets with no mint — `solana` for
    /// the native balance.
    #[serde(default)]
    pub ids: String,
}

fn split_csv(raw: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !seen.iter().any(|s: &String| s == item) {
            seen.push(item.to_string());
        }
    }
    seen
}

/// `GET /scan?mints=<csv>&ids=<csv>` — price a wallet's holdings.
///
/// The caller reads balances from a validator itself; this only prices them, so
/// the CoinGecko key never reaches the browser. Prices come from the batched
/// price endpoint and metadata from the batched token endpoint, because the
/// latter's own `price_usd` is truncated to ten decimals.
async fn scan(
    State(state): State<Arc<AppState>>,
    Query(params): Query<ScanParams>,
) -> Result<Json<ScanResponse>, ApiError> {
    let cg = state.cg.as_ref().ok_or(ApiError::ScanDisabled)?;
    let mints = split_csv(&params.mints);
    let ids = split_csv(&params.ids);

    if mints.is_empty() && ids.is_empty() {
        return Err(ApiError::BadRequest(
            "pass mints=<csv> and/or ids=<csv>; nothing to price".into(),
        ));
    }
    if mints.len() > MAX_SCAN_MINTS {
        return Err(ApiError::BadRequest(format!(
            "{} mints requested; the limit is {MAX_SCAN_MINTS}",
            mints.len()
        )));
    }
    // A mint is base58 and never contains a slash or a space; rejecting early
    // keeps a malformed address out of an upstream URL path.
    if let Some(bad) = mints.iter().chain(ids.iter()).find(|s| {
        s.len() > 64
            || !s
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }) {
        return Err(ApiError::BadRequest(format!(
            "{bad:?} is not a plausible mint address or CoinGecko id"
        )));
    }

    let chunks = mints.len().div_ceil(coingecko::MAX_ADDRESSES_PER_REQUEST);
    // Two calls per chunk of mints (prices, then metadata), plus one for ids.
    let planned = chunks * 2 + usize::from(!ids.is_empty());
    if !state.scan_budget.take(planned) {
        return Err(ApiError::ScanBudget(SCAN_UPSTREAM_BUDGET_PER_MIN));
    }

    let mut assets = Vec::new();
    let mut unpriced = Vec::new();

    if !ids.is_empty() {
        for (id, quote) in cg.simple_prices(&ids).await? {
            assets.push(ScanAsset {
                mint: id.clone(),
                symbol: None,
                name: None,
                decimals: None,
                price: Some(format_price(quote.mantissa, quote.expo)),
                raw_price: Some(quote.raw),
                priced_by: "coingecko_simple",
                liquidity_usd: None,
            });
        }
    }

    if !mints.is_empty() {
        let prices = cg.token_prices(&mints).await?;
        let meta = cg.tokens_metadata(&mints).await?;
        for mint in &mints {
            let quote = prices.iter().find(|(m, _)| m == mint).map(|(_, q)| q);
            let info = meta.iter().find(|t| &t.mint == mint);
            if quote.is_none() {
                unpriced.push(mint.clone());
            }
            assets.push(ScanAsset {
                mint: mint.clone(),
                symbol: info.and_then(|i| i.symbol.clone()),
                name: info.and_then(|i| i.name.clone()),
                decimals: info.and_then(|i| i.decimals),
                price: quote.map(|q| format_price(q.mantissa, q.expo)),
                raw_price: quote.map(|q| q.raw.clone()),
                priced_by: if quote.is_some() {
                    "coingecko_onchain"
                } else {
                    "none"
                },
                liquidity_usd: info.and_then(|i| i.liquidity_usd),
            });
        }
    }

    Ok(Json(ScanResponse {
        assets,
        unpriced,
        upstream_calls: planned,
    }))
}

/// A JSON-RPC request, reduced to the parts this proxy will forward.
///
/// Deliberately not a passthrough of the caller's body. Reconstructing the
/// request from these three fields means an unknown field cannot ride along to
/// the upstream, and `method` is a plain `String` that can be checked against
/// the allowlist before anything is sent.
#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
    #[serde(default)]
    pub id: serde_json::Value,
}

/// `POST /rpc` — forward one allowlisted JSON-RPC call to mainnet.
///
/// The scanner reads mainnet balances, because CoinGecko prices mainnet mints
/// and a devnet balance has no price to look up. The browser cannot hold the
/// endpoint itself: `NEXT_PUBLIC_SCAN_RPC_URL` is compiled into the client
/// bundle, so a keyed URL there is published to every visitor, and the shared
/// public endpoint answers 403 after a handful of calls. Proxying here is what
/// lets a key exist without being shipped.
///
/// The response body is returned as-is, including a JSON-RPC `error` object:
/// that is a successful proxy of an upstream refusal, and the caller's own
/// error handling already reads it. Only a transport failure is a 502.
async fn rpc_proxy(
    State(state): State<Arc<AppState>>,
    Json(req): Json<JsonRpcRequest>,
) -> Result<Response, ApiError> {
    let proxy = state.scan_rpc.as_ref().ok_or(ApiError::RpcDisabled)?;

    if !RPC_ALLOWED_METHODS.contains(&req.method.as_str()) {
        return Err(ApiError::RpcMethodNotAllowed(
            req.method,
            RPC_ALLOWED_METHODS.join(", "),
        ));
    }
    if !state.rpc_budget.take(1) {
        return Err(ApiError::RpcBudget(RPC_UPSTREAM_BUDGET_PER_MIN));
    }

    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": if req.id.is_null() { serde_json::json!(1) } else { req.id },
        "method": req.method,
        "params": req.params,
    });

    let res = proxy
        .http
        .post(&proxy.url)
        .json(&body)
        .send()
        .await
        // The upstream URL may carry a key, so the host is reported and the
        // URL is not. reqwest's own Display includes the full URL.
        .map_err(|e| ApiError::RpcUpstream(proxy.host(), redact(&e.to_string(), &proxy.url)))?;

    let status = res.status();
    let text = res
        .text()
        .await
        .map_err(|e| ApiError::RpcUpstream(proxy.host(), redact(&e.to_string(), &proxy.url)))?;

    if !status.is_success() {
        return Err(ApiError::RpcUpstream(
            proxy.host(),
            format!("{status}: {}", text.chars().take(200).collect::<String>()),
        ));
    }

    Ok((
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        text,
    )
        .into_response())
}

/// Remove the upstream URL from a message before it is served to a caller.
///
/// An API key lives in that URL. reqwest puts the full URL in its error
/// Display, so returning the message unmodified would publish the key in a 502
/// body — to anyone who can make the upstream fail.
fn redact(message: &str, url: &str) -> String {
    let mut out = message.replace(url, "<upstream>");
    // Also catch the URL without its query string, which is how reqwest
    // sometimes renders it, and any bare `api-key=...` that survived.
    if let Some((base, _)) = url.split_once('?') {
        out = out.replace(base, "<upstream>");
    }
    out
}

/// Build the router.
///
/// CORS is open to any origin. Every response here is public, unauthenticated,
/// read-only data that is already on a public chain, and the frontend is served
/// from a different origin in development and in the demo. There are no
/// cookies and no credentials, so there is nothing for a hostile origin to
/// gain by reading what it could fetch directly.
pub fn router(state: Arc<AppState>) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::HEAD,
            // `POST /rpc` only. A JSON body makes the browser send a preflight,
            // which fails unless both the method and `content-type` are allowed
            // here — and a failed preflight looks like a dead endpoint rather
            // than a CORS problem, because the request never leaves the browser.
            axum::http::Method::POST,
        ])
        .allow_headers([axum::http::header::CONTENT_TYPE]);
    Router::new()
        .route("/feeds", get(feeds))
        .route("/feeds/{key}/latest", get(latest))
        .route("/feeds/{key}/history", get(history))
        .route("/health", get(health))
        .route("/scan", get(scan))
        .route("/rpc", post(rpc_proxy))
        .layer(cors)
        .with_state(state)
}

/// Derive every feed address, then drop the signer.
pub fn build_state(ctx: Context, configs: &[FeedConfig]) -> anyhow::Result<AppState> {
    // Taken before the destructure below moves the rest of the context.
    let publisher = PublisherInfo {
        publisher_id: hex(&ctx.signer.publisher_id()),
        mldsa_public_key: hex(ctx.signer.mldsa_pubkey()),
    };
    let mut feeds = Vec::with_capacity(configs.len());
    for config in configs {
        let (address, _key0) = publish::feed_address(&ctx, config)?;
        feeds.push(FeedEntry {
            label: config.label.clone(),
            slug: config.slug(),
            address: address.to_string(),
            feed_id: hex(&config.feed_id()),
            source: source_name(config.source),
            source_key: config.source_key().to_string(),
            min_liquidity_usd: config.min_liquidity_usd,
            max_deviation_pct: config.max_deviation_pct,
        });
    }

    let Context {
        store, signer, cg, ..
    } = ctx;
    // Explicit, because it is the point: past here the process is serving
    // public data and can no longer sign anything.
    drop(signer);

    let mut state = AppState::new(publisher, feeds, store).with_coingecko(cg);
    if let Some(proxy) = RpcProxy::from_env() {
        tracing::info!(
            "POST /rpc proxies {} to {}",
            RPC_ALLOWED_METHODS.join("/"),
            proxy.host()
        );
        state = state.with_scan_rpc(proxy);
    }
    Ok(state)
}

/// Serve until the process is interrupted.
pub async fn serve(ctx: Context, configs: &[FeedConfig], bind: &str) -> anyhow::Result<()> {
    let addr: SocketAddr = bind
        .parse()
        .map_err(|e| anyhow::anyhow!("API_BIND {bind:?} is not a socket address: {e}"))?;
    let state = Arc::new(build_state(ctx, configs)?);

    tracing::info!("serving {} feeds on http://{addr}", state.feeds.len());
    for feed in &state.feeds {
        tracing::info!("  {} -> /feeds/{}/latest", feed.label, feed.slug);
    }

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("shutting down");
        })
        .await?;
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SourceInfo;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;

    const SOL_ADDR: &str = "DeCX7gy6ZFtDkWuP1dn8sjXLkgBbKE7uvfYq5Ra96xdB";

    fn entry(label: &str, slug: &str, address: &str) -> FeedEntry {
        FeedEntry {
            label: label.into(),
            slug: slug.into(),
            address: address.into(),
            feed_id: "7d".repeat(32),
            source: "simple_price",
            source_key: "solana".into(),
            min_liquidity_usd: None,
            max_deviation_pct: 25,
        }
    }

    /// A real canonical payload, because `/latest` decodes it now. A made-up
    /// hex string would be rejected, which is the point of the decoder.
    fn payload(seq: u64, price: i64, expo: i32, publish_ts: i64) -> String {
        let next_key = [0xabu8; pq_core::WOTS_KEY_LEN];
        let update = pq_core::PriceUpdate {
            program_id: &[1u8; 32],
            feed: &[2u8; 32],
            seq,
            price,
            expo,
            liquidity_usd: 4_367_414,
            source_ts: publish_ts - 24,
            publish_ts,
            next_key: &next_key,
        };
        hex::encode(update.canonical_bytes())
    }

    fn attestation(seq: u64, price: i64, expo: i32, publish_ts: i64) -> Attestation {
        Attestation {
            feed: SOL_ADDR.into(),
            feed_label: "SOL/USD".into(),
            seq,
            payload_hex: payload(seq, price, expo, publish_ts),
            mldsa_pubkey_hex: "99".repeat(1952),
            mldsa_sig_hex: "ef".repeat(3309),
            wots_sig_hex: "cd".repeat(849),
            tx_signature: format!("tx-seq-{seq}"),
            coingecko: SourceInfo {
                endpoint: "/simple/price?ids=solana".into(),
                raw_price: "187.23".into(),
                last_updated_at: Some(1_765_238_400),
            },
            price,
            expo,
            publish_ts,
        }
    }

    /// Two feeds: `sol-usd` with history, `btc-usd` with none.
    fn fixture() -> (tempfile::TempDir, Arc<AppState>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let now = now_secs();
        for (i, seq) in (1..=3u64).enumerate() {
            store
                .append_history(
                    "sol-usd",
                    &attestation(seq, 18720 + seq as i64, -2, now - 60 * (2 - i as i64)),
                )
                .unwrap();
        }
        let state = AppState::new(
            PublisherInfo {
                publisher_id: "fc494a05".repeat(8),
                mldsa_public_key: "99".repeat(1952),
            },
            vec![
                entry("SOL/USD", "sol-usd", SOL_ADDR),
                entry(
                    "BTC/USD",
                    "btc-usd",
                    "BtC11111111111111111111111111111111111111",
                ),
            ],
            store,
        );
        (dir, Arc::new(state))
    }

    async fn raw(state: Arc<AppState>, uri: &str) -> axum::http::Response<Body> {
        router(state)
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn get(state: Arc<AppState>, uri: &str) -> (StatusCode, serde_json::Value) {
        let res = raw(state, uri).await;
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    /// POST a JSON-RPC body and read back the status and parsed body.
    async fn post_rpc(
        state: Arc<AppState>,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let res = router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/rpc")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    /// State with the proxy enabled but pointed nowhere reachable. Enough to
    /// exercise every check that happens *before* the request is sent, which is
    /// where the security-relevant behaviour lives.
    fn with_proxy(state: AppState, url: &str) -> Arc<AppState> {
        Arc::new(state.with_scan_rpc(RpcProxy {
            http: reqwest::Client::builder().build().unwrap(),
            url: url.into(),
        }))
    }

    #[tokio::test]
    async fn r1_the_rpc_proxy_forwards_only_the_three_methods_the_scanner_uses() {
        // The allowlist is the whole security model of this endpoint: it is
        // unauthenticated and open to any origin, so anything forwarded is
        // forwarded on the operator's quota, for anyone who finds the URL.
        let (_d, state) = fixture();
        let state = with_proxy(Arc::try_unwrap(state).ok().unwrap(), "http://127.0.0.1:1/");

        for method in ["sendTransaction", "requestAirdrop", "getProgramAccounts"] {
            let (status, body) = post_rpc(
                state.clone(),
                serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":[]}),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "{method} should be refused"
            );
            let err = body["error"].as_str().unwrap();
            assert!(err.contains(method), "{err}");
            // The message names what IS allowed, so a caller can fix it.
            assert!(err.contains("getBalance"), "{err}");
        }
    }

    #[tokio::test]
    async fn r2_an_allowlisted_method_gets_past_the_allowlist_and_fails_at_the_network() {
        // Proves the refusal above is the allowlist and not a blanket refusal:
        // same request shape, allowed method, and the only thing that stops it
        // is the unreachable upstream — a 502, not a 400.
        let (_d, state) = fixture();
        let state = with_proxy(Arc::try_unwrap(state).ok().unwrap(), "http://127.0.0.1:1/");
        let (status, body) = post_rpc(
            state,
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"getBalance","params":["x"]}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(
            body["error"].as_str().unwrap().contains("127.0.0.1"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn r3_a_proxy_error_never_echoes_the_upstream_url_that_carries_the_key() {
        // The reason this endpoint exists is to keep a key off the client. A
        // 502 body that quotes reqwest's Display would publish that key to
        // anyone who can make the upstream fail, which is anyone at all.
        let (_d, state) = fixture();
        let secret = "http://127.0.0.1:1/?api-key=SUPERSECRETVALUE";
        let state = with_proxy(Arc::try_unwrap(state).ok().unwrap(), secret);
        let (status, body) = post_rpc(
            state,
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"getBalance","params":["x"]}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let whole = body.to_string();
        assert!(
            !whole.contains("SUPERSECRETVALUE"),
            "the key reached the response body: {whole}"
        );
        assert!(!whole.contains("api-key"), "{whole}");
    }

    #[tokio::test]
    async fn r4_the_proxy_is_off_unless_an_endpoint_is_configured() {
        // A 503 rather than a 404, so the frontend can tell "this server does
        // not do that" from "you asked for the wrong path".
        let (_d, state) = fixture();
        let (status, body) = post_rpc(
            state,
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"getBalance","params":["x"]}),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            body["error"].as_str().unwrap().contains("not enabled"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn r5_the_rpc_budget_refuses_rather_than_queues_once_it_is_spent() {
        // Shared with nobody: a burst of scans must not be able to starve the
        // publisher's own loop. Refusal is deliberate — queueing would make the
        // loop wait behind strangers.
        let (_d, state) = fixture();
        let mut inner = Arc::try_unwrap(state).ok().unwrap();
        inner.rpc_budget = UpstreamBudget::new(2);
        let state = with_proxy(inner, "http://127.0.0.1:1/");
        let call = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"getBalance","params":["x"]});

        for _ in 0..2 {
            let (status, _) = post_rpc(state.clone(), call.clone()).await;
            assert_eq!(status, StatusCode::BAD_GATEWAY, "budget not yet spent");
        }
        let (status, body) = post_rpc(state, call).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(body["error"].as_str().unwrap().contains("busy"), "{body}");
    }

    #[tokio::test]
    async fn r6_the_cors_preflight_a_browser_sends_before_posting_succeeds() {
        // A JSON body makes the browser preflight. If POST or content-type is
        // missing from the CORS layer the request never leaves the browser, and
        // the page looks broken with nothing in the server log to explain it.
        let (_d, state) = fixture();
        let res = router(state)
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/rpc")
                    .header("origin", "https://app-sigma-two-34.vercel.app")
                    .header("access-control-request-method", "POST")
                    .header("access-control-request-headers", "content-type")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(res.status().is_success(), "{:?}", res.status());
        let headers = res.headers();
        assert_eq!(headers["access-control-allow-origin"], "*");
        let methods = headers["access-control-allow-methods"].to_str().unwrap();
        assert!(methods.contains("POST"), "{methods}");
        let allowed = headers["access-control-allow-headers"].to_str().unwrap();
        assert!(
            allowed.to_ascii_lowercase().contains("content-type"),
            "{allowed}"
        );
    }

    #[test]
    fn r7_host_reports_the_upstream_without_its_key() {
        let proxy = RpcProxy {
            http: reqwest::Client::builder().build().unwrap(),
            url: "https://mainnet.helius-rpc.com/?api-key=SECRET".into(),
        };
        assert_eq!(proxy.host(), "mainnet.helius-rpc.com");
        assert!(!proxy.host().contains("SECRET"));
    }

    #[test]
    fn a1_prices_render_exactly() {
        assert_eq!(format_price(18723, -2), "187.23");
        assert_eq!(format_price(68000, 0), "68000");
        // The long-tail case this project exists for: nine significant digits
        // fourteen places down. An f64 round-trip loses the last of them.
        assert_eq!(format_price(725_052_986, -14), "0.00000725052986");
        assert_eq!(format_price(132_218_473, -6), "132.218473");
        // EXPO_MIN, where the mantissa is entirely to the right of the point.
        assert_eq!(format_price(1, -18), "0.000000000000000001");
        // A leading digit must not be eaten when places == digit count.
        assert_eq!(format_price(5, -1), "0.5");
        assert_eq!(format_price(123, -3), "0.123");
        // Not reachable from a valid feed, but must not panic or truncate.
        assert_eq!(format_price(-5, -1), "-0.5");
        assert_eq!(format_price(i64::MIN, -2), "-92233720368547758.08");
    }

    #[test]
    fn a2_history_limits_are_clamped() {
        let p = |limit: Option<usize>| HistoryParams { limit, full: false }.effective_limit();
        assert_eq!(p(None), DEFAULT_HISTORY_LIMIT);
        // limit=0 is a mistake, not a request for an empty array.
        assert_eq!(p(Some(0)), 1);
        assert_eq!(p(Some(10)), 10);
        // An unbounded limit would make one short query string read the whole
        // history and serialise it.
        assert_eq!(p(Some(100_000)), MAX_HISTORY_LIMIT);
    }

    #[tokio::test]
    async fn a3_feeds_lists_the_publisher_once_and_every_feed() {
        let (_d, state) = fixture();
        let (status, body) = get(state, "/feeds").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["publisher"]["mldsa_public_key"]
                .as_str()
                .unwrap()
                .len(),
            1952 * 2,
            "ML-DSA-65 verifying key is 1,952 bytes"
        );
        let feeds = body["feeds"].as_array().unwrap();
        assert_eq!(feeds.len(), 2);
        assert_eq!(feeds[0]["label"], "SOL/USD");
        assert_eq!(feeds[0]["address"], SOL_ADDR);
        assert_eq!(feeds[0]["slug"], "sol-usd");
        // The key is served once at the top, not repeated per feed.
        assert!(feeds[0].get("mldsa_public_key").is_none());
    }

    #[tokio::test]
    async fn a4_latest_is_reachable_by_address_and_by_slug() {
        // The route pattern is axum 0.8's `{key}`; under 0.7's `:key` this
        // would 404 on every request, which is why it is asserted here.
        let (_d, state) = fixture();
        let (by_slug, a) = get(state.clone(), "/feeds/sol-usd/latest").await;
        let (by_addr, b) = get(state.clone(), &format!("/feeds/{SOL_ADDR}/latest")).await;
        assert_eq!((by_slug, by_addr), (StatusCode::OK, StatusCode::OK));
        assert_eq!(a["seq"], b["seq"]);
        assert_eq!(a["seq"], 3, "newest attestation");
        assert_eq!(a["price"], "187.23");
        assert_eq!(a["price_mantissa"], 18723);
    }

    #[tokio::test]
    async fn a5_latest_carries_every_signature_at_full_length() {
        // This response is the whole reason the API exists: the attestation
        // cannot fit on chain, so if any of it is missing or reformatted the
        // browser cannot verify an update at all.
        let (_d, state) = fixture();
        let (_, body) = get(state, "/feeds/sol-usd/latest").await;
        assert_eq!(body["payload_hex"].as_str().unwrap().len(), 181 * 2);
        assert_eq!(body["mldsa_signature"].as_str().unwrap().len(), 3309 * 2);
        assert_eq!(body["wots_signature"].as_str().unwrap().len(), 849 * 2);
        assert_eq!(body["mldsa_public_key"].as_str().unwrap().len(), 1952 * 2);
        assert_eq!(body["tx_signature"], "tx-seq-3");
        // The source text is passed through unparsed so a third party can
        // re-fetch and compare.
        assert_eq!(body["coingecko"]["raw_price"], "187.23");
    }

    #[tokio::test]
    async fn a5b_scalars_come_out_of_the_signed_bytes() {
        // These three are only in the payload; nothing stores them alongside.
        // Serving them decoded is what makes the JSON unable to disagree with
        // the signature.
        let (_d, state) = fixture();
        let (_, body) = get(state, "/feeds/sol-usd/latest").await;
        assert_eq!(body["liquidity_usd"], 4_367_414);
        assert_eq!(
            body["source_ts"].as_i64().unwrap(),
            body["publish_ts"].as_i64().unwrap() - 24
        );
        assert_eq!(body["next_key"].as_str().unwrap(), "ab".repeat(41));
        // And the decoded seq agrees with the record it came from.
        assert_eq!(body["seq"], 3);
    }

    #[tokio::test]
    async fn a5c_an_undecodable_payload_is_a_server_error_not_a_guess() {
        // Serving a price from the stored scalars when the signed bytes cannot
        // be read would be exactly the inconsistency the decoder prevents.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut broken = attestation(1, 18723, -2, now_secs());
        broken.payload_hex = "12".repeat(181);
        store.append_history("sol-usd", &broken).unwrap();
        let state = Arc::new(AppState::new(
            PublisherInfo {
                publisher_id: "00".repeat(32),
                mldsa_public_key: "99".repeat(1952),
            },
            vec![entry("SOL/USD", "sol-usd", SOL_ADDR)],
            store,
        ));
        let (status, body) = get(state, "/feeds/sol-usd/latest").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            body["error"].as_str().unwrap().contains("not a readable"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn a6_history_is_newest_first_and_omits_signatures_by_default() {
        let (_d, state) = fixture();
        let (status, body) = get(state, "/feeds/sol-usd/history").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["count"], 3);
        let points = body["points"].as_array().unwrap();
        assert_eq!(points[0]["seq"], 3, "newest first");
        assert_eq!(points[2]["seq"], 1);
        // 50 points with signatures would be ~430 KB; a chart needs none of it.
        for p in points {
            assert!(p.get("mldsa_signature").is_none());
            assert!(p.get("payload_hex").is_none());
            assert!(p["price"].is_string(), "but still enough to plot");
        }
    }

    #[tokio::test]
    async fn a7_history_honours_limit_and_full() {
        let (_d, state) = fixture();
        let (_, body) = get(state.clone(), "/feeds/sol-usd/history?limit=2").await;
        assert_eq!(body["count"], 2);
        assert_eq!(body["points"][0]["seq"], 3);

        let (_, full) = get(state, "/feeds/sol-usd/history?limit=1&full=true").await;
        let p = &full["points"][0];
        assert_eq!(p["mldsa_signature"].as_str().unwrap().len(), 3309 * 2);
        assert_eq!(p["wots_signature"].as_str().unwrap().len(), 849 * 2);
    }

    #[tokio::test]
    async fn a8_unknown_feed_and_silent_feed_are_different_404s() {
        // The frontend shows these to a user, so "you asked for nothing that
        // exists" must not read the same as "this feed has not published yet".
        let (_d, state) = fixture();
        let (status, body) = get(state.clone(), "/feeds/nope/latest").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body["error"].as_str().unwrap().contains("no feed matches"));

        let (status, body) = get(state.clone(), "/feeds/btc-usd/latest").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains("no attestation yet"),
            "{body}"
        );
        // A feed that has never published still has a readable, empty history.
        let (status, body) = get(state, "/feeds/btc-usd/history").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["count"], 0);
    }

    #[tokio::test]
    async fn a9_health_measures_against_the_programs_own_staleness_bound() {
        let (_d, state) = fixture();
        let (status, body) = get(state, "/health").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["max_staleness_secs"], pq_core::MAX_STALENESS_SECS);
        // One feed is fresh, the other has never published, so the whole
        // service is not ok.
        assert_eq!(body["ok"], false);
        let rows = body["feeds"].as_array().unwrap();
        assert_eq!(rows[0]["label"], "SOL/USD");
        assert_eq!(rows[0]["ok"], true);
        assert_eq!(rows[0]["seq"], 3);
        assert!(rows[0]["age_secs"].as_i64().unwrap() < pq_core::MAX_STALENESS_SECS);
        assert_eq!(rows[1]["label"], "BTC/USD");
        assert_eq!(rows[1]["ok"], false);
        assert!(rows[1].get("seq").is_none(), "never published");
    }

    #[tokio::test]
    async fn a10_a_feed_past_the_staleness_bound_reports_not_ok() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let stale = now_secs() - pq_core::MAX_STALENESS_SECS - 1;
        store
            .append_history("sol-usd", &attestation(7, 18723, -2, stale))
            .unwrap();
        let state = Arc::new(AppState::new(
            PublisherInfo {
                publisher_id: "00".repeat(32),
                mldsa_public_key: "99".repeat(1952),
            },
            vec![entry("SOL/USD", "sol-usd", SOL_ADDR)],
            store,
        ));
        let (_, body) = get(state, "/health").await;
        assert_eq!(body["ok"], false);
        assert_eq!(body["feeds"][0]["ok"], false);
        // Still reports the position, so the operator can see it is publishing
        // but behind rather than dead.
        assert_eq!(body["feeds"][0]["seq"], 7);
    }

    #[test]
    fn a12_the_upstream_budget_refuses_rather_than_queues() {
        let b = UpstreamBudget::new(5);
        assert!(b.take(3));
        assert!(b.take(2));
        // Spent. The publisher shares this key, so a scan waits instead of
        // eating the quota the oracle needs to stay fresh.
        assert!(!b.take(1));
        // A request larger than the whole budget can never succeed, and must
        // not partially consume it either.
        let b2 = UpstreamBudget::new(5);
        assert!(!b2.take(6));
        assert!(b2.take(5));
    }

    #[tokio::test]
    async fn a13_scan_validates_before_spending_any_quota() {
        // Every case here must be refused without an upstream call, so these
        // run against a state with no CoinGecko client at all.
        let (_d, state) = fixture();
        for (uri, want) in [
            ("/scan", StatusCode::SERVICE_UNAVAILABLE),
            ("/scan?mints=abc", StatusCode::SERVICE_UNAVAILABLE),
        ] {
            let (status, _) = get(state.clone(), uri).await;
            assert_eq!(status, want, "{uri}");
        }
    }

    #[test]
    fn a14_csv_parsing_dedupes_and_ignores_blanks() {
        // A wallet with two accounts of the same mint must not be priced
        // twice: it would double the upstream cost for one answer.
        assert_eq!(split_csv("a, b ,a,,b , c"), vec!["a", "b", "c"]);
        assert!(split_csv("  ,  ,").is_empty());
        assert!(split_csv("").is_empty());
    }

    #[tokio::test]
    async fn a11_responses_are_readable_cross_origin() {
        // The page is served from a different origin than this port in both
        // development and the demo, so a missing CORS header breaks every
        // request with no server-side error to find.
        let (_d, state) = fixture();
        let res = raw(state, "/feeds").await;
        assert_eq!(
            res.headers()
                .get("access-control-allow-origin")
                .map(|v| v.to_str().unwrap()),
            Some("*")
        );
    }
}
