//! A small Solana JSON-RPC client: four methods, over the HTTP client we
//! already have.
//!
//! `solana-client` would do this, but it pulls a very large dependency tree for
//! `getAccountInfo`, `getLatestBlockhash`, `sendTransaction` and
//! `getSignatureStatuses`. Keeping it to those four keeps the publisher's build
//! fast and its lockfile boring.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{method}: {source}")]
    Http {
        method: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("{method}: HTTP {status}: {body}")]
    Status {
        method: &'static str,
        status: u16,
        body: String,
    },
    #[error("{method}: {message} (code {code})")]
    Rpc {
        method: &'static str,
        code: i64,
        message: String,
    },
    #[error("{method}: decoding response: {source}")]
    Decode {
        method: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("{method}: account data was not valid base64: {source}")]
    Base64 {
        method: &'static str,
        #[source]
        source: base64::DecodeError,
    },
    #[error("account {address} does not exist")]
    NoAccount { address: String },
}

#[derive(Deserialize)]
struct Envelope<T> {
    result: Option<T>,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcError {
    code: i64,
    message: String,
}

#[derive(Deserialize)]
struct ValueOf<T> {
    value: T,
}

#[derive(Deserialize)]
struct AccountValue {
    /// `[data, encoding]`.
    data: (String, String),
    owner: String,
}

#[derive(Deserialize)]
struct BlockhashValue {
    blockhash: String,
    #[serde(rename = "lastValidBlockHeight")]
    last_valid_block_height: u64,
}

/// Confirmation state of a submitted transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmation {
    /// Not seen yet. Either still propagating or dropped.
    Unknown,
    /// Landed. `err` is the transaction's own error, if it failed on-chain.
    Landed { status: String, err: Option<String> },
}

pub struct Rpc {
    http: reqwest::Client,
    url: String,
}

impl Rpc {
    pub fn new(http: reqwest::Client, url: impl Into<String>) -> Self {
        Self {
            http,
            url: url.into(),
        }
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: &'static str,
        params: serde_json::Value,
    ) -> Result<T, Error> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let response = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .map_err(|source| Error::Http { method, source })?;

        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|source| Error::Http { method, source })?;
        if !status.is_success() {
            // A rate-limited public endpoint answers 429 here, which is the
            // most likely failure for a per-minute loop on api.devnet.
            return Err(Error::Status {
                method,
                status: status.as_u16(),
                body: text.chars().take(400).collect(),
            });
        }

        let envelope: Envelope<T> =
            serde_json::from_str(&text).map_err(|source| Error::Decode { method, source })?;
        if let Some(e) = envelope.error {
            return Err(Error::Rpc {
                method,
                code: e.code,
                message: e.message,
            });
        }
        envelope.result.ok_or_else(|| Error::Rpc {
            method,
            code: 0,
            message: "response had neither result nor error".into(),
        })
    }

    /// Raw account data, base64-decoded. Also returns the owner so the caller
    /// can confirm the account belongs to the program it expects.
    pub async fn account(&self, address: &str) -> Result<(Vec<u8>, String), Error> {
        const METHOD: &str = "getAccountInfo";
        let result: ValueOf<Option<AccountValue>> = self
            .call(
                "getAccountInfo",
                json!([address, {"encoding": "base64", "commitment": "confirmed"}]),
            )
            .await?;
        let value = result.value.ok_or_else(|| Error::NoAccount {
            address: address.to_string(),
        })?;
        let data = B64
            .decode(value.data.0.as_bytes())
            .map_err(|source| Error::Base64 {
                method: METHOD,
                source,
            })?;
        Ok((data, value.owner))
    }

    /// Latest blockhash and the height past which it expires.
    pub async fn latest_blockhash(&self) -> Result<(String, u64), Error> {
        let result: ValueOf<BlockhashValue> = self
            .call("getLatestBlockhash", json!([{"commitment": "confirmed"}]))
            .await?;
        Ok((result.value.blockhash, result.value.last_valid_block_height))
    }

    /// Submit a signed transaction. Preflight stays on: it turns a doomed
    /// transaction into an error here rather than a spent key position.
    pub async fn send_transaction(&self, wire: &[u8]) -> Result<String, Error> {
        self.call(
            "sendTransaction",
            json!([
                B64.encode(wire),
                {"encoding": "base64", "preflightCommitment": "confirmed", "maxRetries": 3}
            ]),
        )
        .await
    }

    pub async fn confirmation(&self, signature: &str) -> Result<Confirmation, Error> {
        #[derive(Deserialize)]
        struct Status {
            #[serde(rename = "confirmationStatus")]
            confirmation_status: Option<String>,
            err: Option<serde_json::Value>,
        }
        let result: ValueOf<Vec<Option<Status>>> = self
            .call(
                "getSignatureStatuses",
                json!([[signature], {"searchTransactionHistory": true}]),
            )
            .await?;
        Ok(match result.value.into_iter().next().flatten() {
            None => Confirmation::Unknown,
            Some(s) => Confirmation::Landed {
                status: s.confirmation_status.unwrap_or_else(|| "processed".into()),
                err: s.err.map(|e| e.to_string()),
            },
        })
    }

    pub async fn block_height(&self) -> Result<u64, Error> {
        self.call("getBlockHeight", json!([{"commitment": "confirmed"}]))
            .await
    }
}

/// `SetComputeUnitLimit`, hand-encoded.
///
/// Verification measured at 34,319 CU, so the 200,000 default would be fine —
/// but requesting a realistic limit is what lets the scheduler pack the block,
/// and `docs/measurements.md` records the transaction size *with* this
/// instruction present, so removing it would change the budget.
pub fn compute_unit_limit_data(units: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity(5);
    data.push(0x02); // SetComputeUnitLimit
    data.extend_from_slice(&units.to_le_bytes());
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r1_compute_budget_instruction_is_the_documented_encoding() {
        // Discriminant 2, then a little-endian u32.
        assert_eq!(
            compute_unit_limit_data(60_000),
            vec![0x02, 0x60, 0xea, 0, 0]
        );
        assert_eq!(u32::from_le_bytes([0x60, 0xea, 0, 0]), 60_000);
    }

    #[test]
    fn r2_an_rpc_error_is_surfaced_not_swallowed() {
        let body = r#"{"jsonrpc":"2.0","error":{"code":-32002,
            "message":"Transaction simulation failed: Error processing Instruction 0"},"id":1}"#;
        let envelope: Envelope<serde_json::Value> = serde_json::from_str(body).unwrap();
        assert!(envelope.result.is_none());
        let e = envelope.error.unwrap();
        assert_eq!(e.code, -32002);
        assert!(e.message.contains("simulation failed"));
    }

    #[test]
    fn r3_account_response_shape() {
        let body = r#"{"jsonrpc":"2.0","result":{"context":{"slot":531142978},
            "value":{"data":["AQID","base64"],"executable":false,"lamports":1447680,
            "owner":"D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD","rentEpoch":0,
            "space":166}},"id":1}"#;
        let env: Envelope<ValueOf<Option<AccountValue>>> = serde_json::from_str(body).unwrap();
        let value = env.result.unwrap().value.unwrap();
        assert_eq!(B64.decode(value.data.0).unwrap(), vec![1, 2, 3]);
        assert_eq!(value.owner, "D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD");
    }

    #[test]
    fn r4_a_missing_account_is_distinguishable_from_an_error() {
        // getAccountInfo returns value: null for an address that does not
        // exist. That means "run init-feeds", not "the RPC failed".
        let body = r#"{"jsonrpc":"2.0","result":{"context":{"slot":1},"value":null},"id":1}"#;
        let env: Envelope<ValueOf<Option<AccountValue>>> = serde_json::from_str(body).unwrap();
        assert!(env.result.unwrap().value.is_none());
    }

    #[test]
    fn r5_signature_status_shapes() {
        let pending = r#"{"jsonrpc":"2.0","result":{"context":{"slot":1},"value":[null]},"id":1}"#;
        let env: Envelope<ValueOf<Vec<Option<serde_json::Value>>>> =
            serde_json::from_str(pending).unwrap();
        assert!(env.result.unwrap().value[0].is_none());

        let landed = r#"{"jsonrpc":"2.0","result":{"context":{"slot":1},"value":[
            {"confirmationStatus":"confirmed","confirmations":1,"err":null,"slot":531}]},"id":1}"#;
        let env: Envelope<ValueOf<Vec<Option<serde_json::Value>>>> =
            serde_json::from_str(landed).unwrap();
        let v = env.result.unwrap();
        assert_eq!(
            v.value[0].as_ref().unwrap()["confirmationStatus"],
            "confirmed"
        );
    }
}
