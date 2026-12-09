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
