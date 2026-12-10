//! CoinGecko client.
//!
//! Response shapes here are the ones captured in `docs/coingecko-notes.md` on
//! 2026-12-09 against the project's Analyst key — verified, not taken from
//! documentation.
//!
//! The one thing to be careful about: `/simple/price` returns `usd` as a JSON
//! **number**, while the on-chain endpoint returns a 45-digit **string**. A
//! number deserialised into `f64` would lose digits before the value is signed,
//! so prices are read as [`RawValue`] — the literal source text — and handed
//! straight to [`pq_core::parse_decimal_price`].

use std::{collections::HashMap, time::Duration};

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::config::{FeedConfig, Source};

/// Per-request timeout from `plan.md` §7.2.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Attempts per request, including the first.
const MAX_ATTEMPTS: u32 = 3;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("COINGECKO_API_KEY is not set")]
    MissingKey,
    #[error("building the HTTP client: {0}")]
    Client(#[source] reqwest::Error),
    #[error("{endpoint}: {source}")]
    Http {
        endpoint: String,
        #[source]
        source: reqwest::Error,
    },
    /// CoinGecko reports a Pro key against the free host as a 400 with
    /// `error_code: 10010`, not a 401 — see docs/coingecko-notes.md gotcha 1.
    #[error("{endpoint}: HTTP {status}: {body}")]
    Status {
        endpoint: String,
        status: u16,
        body: String,
    },
    #[error("{endpoint}: decoding response: {source}")]
    Decode {
        endpoint: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("{endpoint}: response had no entry for {key:?}")]
    Missing { endpoint: String, key: String },
    #[error("{endpoint}: price {raw:?} did not parse: {source}")]
    Price {
        endpoint: String,
        raw: String,
        #[source]
        source: pq_core::PriceParseError,
    },
}

/// A price as read from CoinGecko, already away from any float.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quote {
    pub mantissa: i64,
    pub expo: i32,
    /// The literal text CoinGecko returned, recorded in the attestation so a
    /// third party can re-derive the mantissa themselves.
    pub raw: String,
    /// `last_updated_at`, or `None` where the endpoint does not report it.
    pub source_ts: Option<i64>,
}

pub struct Client {
    http: reqwest::Client,
    base_url: String,
    key_header: String,
    api_key: String,
}

impl Client {
    /// Build from the environment. Base URL and header name are configurable
    /// because the Pro and Demo plans require different pairings of the two.
    pub fn from_env() -> Result<Self, Error> {
        let api_key = std::env::var("COINGECKO_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty())
            .ok_or(Error::MissingKey)?;
        let base_url = std::env::var("COINGECKO_BASE_URL")
            .unwrap_or_else(|_| "https://pro-api.coingecko.com/api/v3".into());
        let key_header =
            std::env::var("COINGECKO_KEY_HEADER").unwrap_or_else(|_| "x-cg-pro-api-key".into());

        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent("permafrost-oracle-publisher/0.1")
            .build()
            .map_err(Error::Client)?;

        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            key_header,
            api_key,
        })
    }

    /// Host and header in use, without the key. Logged at startup because a
    /// mismatched pair is the most common configuration failure.
    pub fn describe(&self) -> String {
        format!("{} via {}", self.base_url, self.key_header)
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<String, Error> {
        let url = format!("{}{path}", self.base_url);
        let endpoint = path.to_string();
        let mut backoff = Duration::from_millis(500);
        let mut last: Option<Error> = None;

        for attempt in 1..=MAX_ATTEMPTS {
            let result = self
                .http
                .get(&url)
                .header(self.key_header.as_str(), self.api_key.as_str())
                .query(query)
                .send()
                .await;

            match result {
                Ok(response) => {
                    let status = response.status();
                    let body = response.text().await.map_err(|source| Error::Http {
                        endpoint: endpoint.clone(),
                        source,
                    });
                    match body {
                        Ok(body) if status.is_success() => return Ok(body),
                        Ok(body) => {
                            let err = Error::Status {
                                endpoint: endpoint.clone(),
                                status: status.as_u16(),
                                // Truncated: CoinGecko error bodies are short,
                                // but an HTML error page from a proxy is not.
                                body: body.chars().take(400).collect(),
                            };
                            // A client error will not fix itself on retry; only
                            // 429 and 5xx are worth another attempt.
                            if status.as_u16() != 429 && !status.is_server_error() {
                                return Err(err);
                            }
                            last = Some(err);
                        }
                        Err(err) => last = Some(err),
                    }
                }
                Err(source) => {
                    last = Some(Error::Http {
                        endpoint: endpoint.clone(),
                        source,
                    })
                }
            }

            if attempt < MAX_ATTEMPTS {
                tracing::warn!("{endpoint}: attempt {attempt} failed, retrying in {backoff:?}");
                tokio::time::sleep(backoff).await;
                backoff *= 2;
            }
        }
        Err(last.expect("at least one attempt ran"))
    }

    /// Fetch one feed's price.
    pub async fn quote(&self, feed: &FeedConfig) -> Result<Quote, Error> {
        match feed.source {
            Source::SimplePrice => self.simple_price(feed.source_key()).await,
            Source::OnchainToken => self.onchain_token_price(feed.source_key()).await,
        }
    }

    async fn simple_price(&self, id: &str) -> Result<Quote, Error> {
        const PATH: &str = "/simple/price";
        let body = self
            .get(
                PATH,
                &[
                    ("ids", id),
                    ("vs_currencies", "usd"),
                    ("include_last_updated_at", "true"),
                ],
            )
            .await?;
        parse_simple_price(&body, id, PATH)
    }

    async fn onchain_token_price(&self, mint: &str) -> Result<Quote, Error> {
        let path = format!("/onchain/simple/networks/solana/token_price/{mint}");
        let body = self.get(&path, &[]).await?;
        parse_onchain_token_price(&body, mint, &path)
    }

    /// Liquidity for a long-tail feed, in whole USD.
    ///
    /// On the token endpoint the field is `total_reserve_in_usd`. A pool object
    /// uses `reserve_in_usd` — a different field that is easy to confuse.
    pub async fn token_liquidity_usd(&self, mint: &str) -> Result<u64, Error> {
        let path = format!("/onchain/networks/solana/tokens/{mint}");
        let body = self.get(&path, &[]).await?;
        parse_token_liquidity(&body, &path)
    }
}

// --- parsing, split out so it can be tested against captured responses ------

#[derive(Deserialize)]
struct SimplePriceEntry<'a> {
    /// Borrowed as raw JSON so a number keeps every digit it was sent with.
    #[serde(borrow)]
    usd: Option<&'a RawValue>,
    last_updated_at: Option<i64>,
}

pub fn parse_simple_price(body: &str, id: &str, endpoint: &str) -> Result<Quote, Error> {
    let map: HashMap<String, SimplePriceEntry> =
        serde_json::from_str(body).map_err(|source| Error::Decode {
            endpoint: endpoint.to_string(),
            source,
        })?;
    let entry = map.get(id).ok_or_else(|| Error::Missing {
        endpoint: endpoint.to_string(),
        key: id.to_string(),
    })?;
    let raw = entry
        .usd
        .ok_or_else(|| Error::Missing {
            endpoint: endpoint.to_string(),
            key: format!("{id}.usd"),
        })?
        .get()
        .trim()
        .to_string();
    let (mantissa, expo) = pq_core::parse_decimal_price(&raw).map_err(|source| Error::Price {
        endpoint: endpoint.to_string(),
        raw: raw.clone(),
        source,
    })?;
    Ok(Quote {
        mantissa,
        expo,
        raw,
        source_ts: entry.last_updated_at,
    })
}

#[derive(Deserialize)]
struct OnchainEnvelope<'a> {
    #[serde(borrow)]
    data: OnchainData<'a>,
}
#[derive(Deserialize)]
struct OnchainData<'a> {
    #[serde(borrow)]
    attributes: OnchainAttributes<'a>,
}
#[derive(Deserialize)]
struct OnchainAttributes<'a> {
    #[serde(borrow)]
    token_prices: HashMap<String, &'a str>,
}

/// The on-chain endpoint already returns decimal strings, so there is no float
/// hazard here — only the 45-digit precision that `parse_decimal_price` exists
/// to truncate correctly.
///
/// It reports no timestamp, so [`Quote::source_ts`] is `None` and the caller
/// supplies its own observation time.
pub fn parse_onchain_token_price(body: &str, mint: &str, endpoint: &str) -> Result<Quote, Error> {
    let parsed: OnchainEnvelope = serde_json::from_str(body).map_err(|source| Error::Decode {
        endpoint: endpoint.to_string(),
        source,
    })?;
    // Mint addresses are case-sensitive base58 and CoinGecko echoes them back
    // verbatim, but a single-mint request has exactly one entry, so fall back
    // to it rather than failing on an unexpected key.
    let raw = parsed
        .attributes_price(mint)
        .ok_or_else(|| Error::Missing {
            endpoint: endpoint.to_string(),
            key: mint.to_string(),
        })?
        .trim()
        .to_string();
    let (mantissa, expo) = pq_core::parse_decimal_price(&raw).map_err(|source| Error::Price {
        endpoint: endpoint.to_string(),
        raw: raw.clone(),
        source,
    })?;
    Ok(Quote {
        mantissa,
        expo,
        raw,
        source_ts: None,
    })
}

impl OnchainEnvelope<'_> {
    fn attributes_price(&self, mint: &str) -> Option<&str> {
        let prices = &self.data.attributes.token_prices;
        prices.get(mint).copied().or_else(|| match prices.len() {
            1 => prices.values().next().copied(),
            _ => None,
        })
    }
}

#[derive(Deserialize)]
struct TokenEnvelope {
    data: TokenData,
}
#[derive(Deserialize)]
struct TokenData {
    attributes: TokenAttributes,
}
#[derive(Deserialize)]
struct TokenAttributes {
    total_reserve_in_usd: Option<String>,
}

pub fn parse_token_liquidity(body: &str, endpoint: &str) -> Result<u64, Error> {
    let parsed: TokenEnvelope = serde_json::from_str(body).map_err(|source| Error::Decode {
        endpoint: endpoint.to_string(),
        source,
    })?;
    let raw = parsed
        .data
        .attributes
        .total_reserve_in_usd
        .ok_or_else(|| Error::Missing {
            endpoint: endpoint.to_string(),
            key: "total_reserve_in_usd".into(),
        })?;
    // Whole dollars are all the floor needs, and truncating keeps the check
    // conservative: a pool just under the floor is never rounded up past it.
    let whole = raw.split('.').next().unwrap_or("0");
    whole.parse::<u64>().map_err(|_| Error::Missing {
        endpoint: endpoint.to_string(),
        key: format!("total_reserve_in_usd={raw:?} is not a number"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captured 2026-12-09; see docs/coingecko-notes.md.
    const SIMPLE_PRICE: &str = r#"{"solana":{"usd":60.07,"last_updated_at":1796804288},
                                   "bitcoin":{"usd":48072,"last_updated_at":1796804298}}"#;

    const ONCHAIN_PRICE: &str = r#"{"data":{"type":"simple_token_price","attributes":{
        "token_prices":{
          "SPCXxcqXj6e5dJDVNovHN8744zkbhM2bYudU45BimGb":
            "132.21847398322933838159397185020929401509874"}}}}"#;

    const TOKEN_INFO: &str = r#"{"data":{"attributes":{
        "name":"SpaceX - Backpack Securities","symbol":"SPCX","decimals":6,
        "total_reserve_in_usd":"4345952.836369209086558308",
        "price_usd":"132.2184739832"}}}"#;

    #[test]
    fn g1_simple_price_keeps_every_digit_of_a_json_number() {
        let q = parse_simple_price(SIMPLE_PRICE, "solana", "/simple/price").unwrap();
        assert_eq!(q.raw, "60.07");
        assert_eq!((q.mantissa, q.expo), (6007, -2));
        assert_eq!(q.source_ts, Some(1_796_804_288));
    }

    #[test]
    fn g2_an_integer_price_parses() {
        let q = parse_simple_price(SIMPLE_PRICE, "bitcoin", "/simple/price").unwrap();
        assert_eq!(q.raw, "48072");
        assert_eq!((q.mantissa, q.expo), (48072, 0));
    }

    #[test]
    fn g3_a_json_number_never_passes_through_f64() {
        // The whole reason for reading `usd` as RawValue. 17 significant digits
        // survive the parser; an f64 round-trip would not reproduce them.
        let body = r#"{"x":{"usd":0.12345678901234567,"last_updated_at":1}}"#;
        let q = parse_simple_price(body, "x", "/simple/price").unwrap();
        assert_eq!(q.raw, "0.12345678901234567");
        // Truncated to 9 significant digits, never rounded up:
        // 0.123456789 == 123456789e-9.
        assert_eq!((q.mantissa, q.expo), (123_456_789, -9));
    }

    #[test]
    fn g4_onchain_45_digit_string_truncates_as_tested_in_pq_core() {
        let q = parse_onchain_token_price(
            ONCHAIN_PRICE,
            "SPCXxcqXj6e5dJDVNovHN8744zkbhM2bYudU45BimGb",
            "/onchain",
        )
        .unwrap();
        assert_eq!((q.mantissa, q.expo), (132_218_473, -6));
        assert!(q.source_ts.is_none(), "this endpoint reports no timestamp");
    }

    #[test]
    fn g5_a_single_mint_response_is_accepted_even_if_the_key_differs() {
        // Guards against a case-normalising proxy turning a valid read into a
        // skipped update.
        let q = parse_onchain_token_price(ONCHAIN_PRICE, "some-other-mint", "/onchain").unwrap();
        assert_eq!((q.mantissa, q.expo), (132_218_473, -6));
    }

    #[test]
    fn g6_liquidity_reads_total_reserve_and_truncates() {
        // `reserve_in_usd` on a pool object is a different field; this one is
        // the token endpoint's.
        assert_eq!(
            parse_token_liquidity(TOKEN_INFO, "/tokens").unwrap(),
            4_345_952
        );
    }

    #[test]
    fn g7_missing_fields_are_named_not_defaulted() {
        let err = parse_simple_price(SIMPLE_PRICE, "dogecoin", "/simple/price").unwrap_err();
        assert!(matches!(err, Error::Missing { .. }), "got {err:?}");

        let err = parse_token_liquidity(r#"{"data":{"attributes":{}}}"#, "/tokens").unwrap_err();
        assert!(matches!(err, Error::Missing { .. }), "got {err:?}");

        // A price that cannot be represented must be an error, not a zero.
        let body = r#"{"x":{"usd":0,"last_updated_at":1}}"#;
        let err = parse_simple_price(body, "x", "/simple/price").unwrap_err();
        assert!(matches!(err, Error::Price { .. }), "got {err:?}");
    }
}

// --- batched lookups, for the exposure scanner -----------------------------
//
// The oracle prices one feed at a time. The scanner prices a whole wallet, so
// it needs the batched endpoints. Two of them, and the split matters:
//
//   /onchain/simple/networks/solana/token_price/{csv}   prices, full precision
//   /onchain/networks/solana/tokens/multi/{csv}         symbol, name, decimals
//
// The metadata endpoint also returns a `price_usd`, and it is **truncated to
// ten decimal places**. Measured on 2026-12-09: SPCX came back as
// `138.4445969291` there against `138.44459692913464236367630053029229777680748`
// from the price endpoint. Reading prices from the metadata response would
// silently throw away digits, which is the exact failure this project exists to
// avoid, so prices only ever come from the price endpoint.

/// Addresses per request. CoinGecko accepts more on the price endpoint, but
/// `tokens/multi` is capped at 30, and using one chunk size for both keeps the
/// two responses aligned.
pub const MAX_ADDRESSES_PER_REQUEST: usize = 30;

/// What the scanner shows in the token column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenInfo {
    pub mint: String,
    pub symbol: Option<String>,
    pub name: Option<String>,
    pub decimals: Option<u8>,
    /// `total_reserve_in_usd`, in whole USD. Thin pools price badly.
    pub liquidity_usd: Option<u64>,
}

impl Client {
    /// Prices for many mints. Unpriced mints are simply absent from the result.
    pub async fn token_prices(&self, mints: &[String]) -> Result<Vec<(String, Quote)>, Error> {
        let mut out = Vec::new();
        for chunk in mints.chunks(MAX_ADDRESSES_PER_REQUEST) {
            let path = format!(
                "/onchain/simple/networks/solana/token_price/{}",
                chunk.join(",")
            );
            let body = self.get(&path, &[]).await?;
            out.extend(parse_token_prices(&body, &path)?);
        }
        Ok(out)
    }

    /// Symbol, name, decimals and pool reserve for many mints.
    pub async fn tokens_metadata(&self, mints: &[String]) -> Result<Vec<TokenInfo>, Error> {
        let mut out = Vec::new();
        for chunk in mints.chunks(MAX_ADDRESSES_PER_REQUEST) {
            let path = format!("/onchain/networks/solana/tokens/multi/{}", chunk.join(","));
            let body = self.get(&path, &[]).await?;
            out.extend(parse_tokens_metadata(&body, &path)?);
        }
        Ok(out)
    }
}

#[derive(Deserialize)]
struct TokenPricesEnvelope {
    data: TokenPricesData,
}
#[derive(Deserialize)]
struct TokenPricesData {
    attributes: TokenPricesAttributes,
}
#[derive(Deserialize)]
struct TokenPricesAttributes {
    /// Values arrive as JSON *strings* here, not numbers, so every digit
    /// survives transport without needing `RawValue`.
    token_prices: HashMap<String, Option<String>>,
}

/// Parse the batched price response.
///
/// A mint CoinGecko cannot price is dropped rather than reported as zero: the
/// scanner has to say "no market data" for it, and a zero would read as a
/// token that is genuinely worthless.
pub fn parse_token_prices(body: &str, endpoint: &str) -> Result<Vec<(String, Quote)>, Error> {
    let envelope: TokenPricesEnvelope =
        serde_json::from_str(body).map_err(|source| Error::Decode {
            endpoint: endpoint.to_string(),
            source,
        })?;
    let mut out = Vec::new();
    for (mint, raw) in envelope.data.attributes.token_prices {
        let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else {
            continue;
        };
        // Through pq-core, never f64, so a scanner price and a signed price
        // are the same number (CLAUDE.md rule 3).
        match pq_core::parse_decimal_price(&raw) {
            Ok((mantissa, expo)) => out.push((
                mint,
                Quote {
                    mantissa,
                    expo,
                    raw,
                    source_ts: None,
                },
            )),
            // An unparseable price is not worth failing the whole wallet for.
            Err(e) => tracing::warn!("{endpoint}: {mint}: ignoring price {raw:?}: {e}"),
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

#[derive(Deserialize)]
struct MultiTokenEnvelope {
    data: Vec<MultiTokenEntry>,
}
#[derive(Deserialize)]
struct MultiTokenEntry {
    attributes: MultiTokenAttributes,
}
#[derive(Deserialize)]
struct MultiTokenAttributes {
    address: Option<String>,
    symbol: Option<String>,
    name: Option<String>,
    decimals: Option<u8>,
    total_reserve_in_usd: Option<String>,
}

/// Parse the batched metadata response. `price_usd` is deliberately ignored.
pub fn parse_tokens_metadata(body: &str, endpoint: &str) -> Result<Vec<TokenInfo>, Error> {
    let envelope: MultiTokenEnvelope =
        serde_json::from_str(body).map_err(|source| Error::Decode {
            endpoint: endpoint.to_string(),
            source,
        })?;
    Ok(envelope
        .data
        .into_iter()
        .filter_map(|entry| {
            let a = entry.attributes;
            Some(TokenInfo {
                mint: a.address?,
                symbol: a.symbol,
                name: a.name,
                decimals: a.decimals,
                // Reserve comes with a long fraction; whole dollars is all the
                // scanner shows, and truncating is safe for a display figure.
                liquidity_usd: a
                    .total_reserve_in_usd
                    .and_then(|r| r.split('.').next().map(str::to_string))
                    .and_then(|whole| whole.parse().ok()),
            })
        })
        .collect())
}

impl Client {
    /// Prices for many CoinGecko ids in one request.
    ///
    /// `/simple/price` returns `usd` as a JSON *number*, so these go through
    /// `RawValue` and `pq-core` rather than any float (CLAUDE.md rule 3).
    pub async fn simple_prices(&self, ids: &[String]) -> Result<Vec<(String, Quote)>, Error> {
        const PATH: &str = "/simple/price";
        let joined = ids.join(",");
        let body = self
            .get(
                PATH,
                &[
                    ("ids", joined.as_str()),
                    ("vs_currencies", "usd"),
                    ("include_last_updated_at", "true"),
                ],
            )
            .await?;
        parse_simple_prices(&body, PATH)
    }
}

/// Parse a multi-id `/simple/price` response.
///
/// An id with no `usd` is dropped, not zeroed: the scanner must say "no market
/// data" rather than show a balance as worthless.
pub fn parse_simple_prices(body: &str, endpoint: &str) -> Result<Vec<(String, Quote)>, Error> {
    let map: HashMap<String, SimplePriceEntry> =
        serde_json::from_str(body).map_err(|source| Error::Decode {
            endpoint: endpoint.to_string(),
            source,
        })?;
    let mut out = Vec::new();
    for (id, entry) in map {
        let Some(raw) = entry.usd else { continue };
        let raw = raw.get().trim().to_string();
        match pq_core::parse_decimal_price(&raw) {
            Ok((mantissa, expo)) => out.push((
                id,
                Quote {
                    mantissa,
                    expo,
                    raw,
                    source_ts: entry.last_updated_at,
                },
            )),
            Err(e) => tracing::warn!("{endpoint}: {id}: ignoring price {raw:?}: {e}"),
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    /// Captured from CoinGecko on 2026-12-09. Prices arrive as strings here
    /// and carry far more precision than an f64 holds.
    const TOKEN_PRICES: &str = r#"{"data":{"id":"6dc0f74c","type":"simple_token_price",
      "attributes":{"token_prices":{
        "GJAFwWjJ3vnTsrQVabjBVK2TYB1YtRCQXRDfDgUnpump":"0.0116618241743897055260053134096765098211762085",
        "SPCXxcqXj6e5dJDVNovHN8744zkbhM2bYudU45BimGb":"138.44459692913464236367630053029229777680748"}}}}"#;

    const MULTI: &str = r#"{"data":[
      {"attributes":{"address":"SPCXxcqXj6e5dJDVNovHN8744zkbhM2bYudU45BimGb","symbol":"SPCX",
        "name":"SpaceX - Backpack Securities","decimals":6,"price_usd":"138.4445969291",
        "total_reserve_in_usd":"3991887.036461711710250288"}},
      {"attributes":{"address":"GJAFwWjJ3vnTsrQVabjBVK2TYB1YtRCQXRDfDgUnpump","symbol":"ACT",
        "name":"Act I : The AI Prophecy","decimals":6,"price_usd":"0.01166182417",
        "total_reserve_in_usd":"732605.659756114607676390746728346643182261252868734226847554986751612988"}}]}"#;

    #[test]
    fn b1_batched_prices_keep_every_digit_they_were_sent() {
        let prices = parse_token_prices(TOKEN_PRICES, "/t").unwrap();
        assert_eq!(prices.len(), 2);
        let spcx = &prices[1];
        assert!(spcx.0.starts_with("SPCX"));
        // Nine significant digits, truncated downward, exactly as a signed
        // feed price would be.
        assert_eq!((spcx.1.mantissa, spcx.1.expo), (138_444_596, -6));
        // And the full source text survives for the page to show.
        assert_eq!(spcx.1.raw, "138.44459692913464236367630053029229777680748");
        let act = &prices[0];
        assert_eq!((act.1.mantissa, act.1.expo), (116_618_241, -10));
    }

    #[test]
    fn b2_metadata_ignores_its_own_truncated_price() {
        // The metadata endpoint reports 138.4445969291 -- ten decimals, four
        // digits short of the price endpoint. Reading prices from here would
        // silently lose them, so TokenInfo has no price field at all.
        let meta = parse_tokens_metadata(MULTI, "/m").unwrap();
        assert_eq!(meta.len(), 2);
        assert_eq!(meta[0].symbol.as_deref(), Some("SPCX"));
        assert_eq!(meta[0].decimals, Some(6));
        assert_eq!(meta[0].liquidity_usd, Some(3_991_887));
        assert_eq!(meta[1].symbol.as_deref(), Some("ACT"));
        // A reserve with 60 fractional digits must not overflow the parse.
        assert_eq!(meta[1].liquidity_usd, Some(732_605));
    }

    #[test]
    fn b3_an_unpriced_mint_is_absent_not_zero() {
        // Showing an unpriced balance as $0 would read as worthless rather
        // than unknown, and the scanner has to tell those apart.
        let body = r#"{"data":{"id":"x","type":"simple_token_price","attributes":
          {"token_prices":{"MintA":null,"MintB":"","MintC":"1.5"}}}}"#;
        let prices = parse_token_prices(body, "/t").unwrap();
        assert_eq!(prices.len(), 1);
        assert_eq!(prices[0].0, "MintC");
        assert_eq!((prices[0].1.mantissa, prices[0].1.expo), (15, -1));
    }

    #[test]
    fn b4_batched_simple_prices_parse_numbers_without_a_float() {
        let body = r#"{"solana":{"usd":62.87,"last_updated_at":1796829177},
                       "bitcoin":{"usd":68412.123456789012345,"last_updated_at":1796829180}}"#;
        let prices = parse_simple_prices(body, "/simple/price").unwrap();
        assert_eq!(prices.len(), 2);
        let btc = &prices[0];
        assert_eq!(btc.0, "bitcoin");
        // 17 significant digits in, 9 kept, truncated downward -- an f64 would
        // have rounded the tail before we ever saw it.
        assert_eq!((btc.1.mantissa, btc.1.expo), (684_121_234, -4));
        assert_eq!(btc.1.source_ts, Some(1_796_829_180));
        let sol = &prices[1];
        assert_eq!((sol.1.mantissa, sol.1.expo), (6_287, -2));
    }

    #[test]
    fn b5_a_malformed_body_is_an_error_not_an_empty_wallet() {
        // An empty result would make the scanner report a wallet as holding
        // nothing priceable, which is indistinguishable from safety.
        assert!(parse_token_prices("not json", "/t").is_err());
        assert!(parse_tokens_metadata("{\"nope\":1}", "/m").is_err());
        assert!(parse_simple_prices("[]", "/simple/price").is_err());
    }
}
